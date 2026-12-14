//! How long some of the frame's passes take on the GPU - for the engine
//! log's `debug` line (see docs/engine_log.md). Timestamp queries, read back
//! without waiting: while one frame's times are on their way back, the next
//! frames go unmeasured, so it's a sample of the frames, not every one.
//! Needs the GPU to have timestamp queries; without them it measures nothing.

use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

/// The passes timed, in the order the log says them.
#[derive(Clone, Copy)]
pub(crate) enum Span {
    /// The frustum culling (see render_pipeline::culling).
    Cull,
    /// The scene's opaque pass: the sky and every solid mesh.
    Opaque,
}

pub(crate) const SPANS: usize = 2;
pub(crate) const SPAN_NAMES: [&str; SPANS] = ["cull", "opaque"];

const IDLE: u8 = 0;
const PENDING: u8 = 1;
const READY: u8 = 2;

/// The most marks a frame takes.
const MARKS: u32 = 64;

pub(crate) struct GpuTimer {
    queries: Option<Queries>,
    marks: Option<Marks>,
}

/// Timestamps written between the frame's steps, straight onto the encoder -
/// needs TIMESTAMP_QUERY_INSIDE_ENCODERS.
struct Marks {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    period: f32,
    state: Arc<AtomicU8>,
    active: bool,
    /// This frame's marks' names, and those of the frame being read back.
    names: Vec<String>,
    reading: Vec<String>,
}

struct Queries {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    /// Nanoseconds per timestamp tick.
    period: f32,
    /// Whether `readback` is free, mapping, or holds a frame's times.
    state: Arc<AtomicU8>,
    /// Measuring this frame - only when `readback` is free.
    active: bool,
    /// Which spans were written this frame (one bit each).
    written: Cell<u32>,
    /// Which spans the frame being read back wrote.
    reading: u32,
}

impl GpuTimer {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let queries = device.features().contains(wgpu::Features::TIMESTAMP_QUERY).then(|| {
            let size = (SPANS * 2 * std::mem::size_of::<u64>()) as u64;
            Queries {
                set: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("gpu_timer"), ty: wgpu::QueryType::Timestamp, count: (SPANS * 2) as u32 }),
                resolve: device.create_buffer(&wgpu::BufferDescriptor { label: Some("gpu_timer_resolve"), size, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }),
                readback: device.create_buffer(&wgpu::BufferDescriptor { label: Some("gpu_timer_readback"), size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
                period: queue.get_timestamp_period(),
                state: Arc::new(AtomicU8::new(IDLE)),
                active: false,
                written: Cell::new(0),
                reading: 0,
            }
        });
        let both = wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        let marks = device.features().contains(both).then(|| {
            let size = MARKS as u64 * std::mem::size_of::<u64>() as u64;
            Marks {
                set: device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("gpu_marks"), ty: wgpu::QueryType::Timestamp, count: MARKS }),
                resolve: device.create_buffer(&wgpu::BufferDescriptor { label: Some("gpu_marks_resolve"), size, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }),
                readback: device.create_buffer(&wgpu::BufferDescriptor { label: Some("gpu_marks_readback"), size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
                period: queue.get_timestamp_period(),
                state: Arc::new(AtomicU8::new(IDLE)),
                active: false,
                names: Vec::new(),
                reading: Vec::new(),
            }
        });
        Self { queries, marks }
    }

    /// Starts a frame's marks: an earlier frame's steps, in ms each, if
    /// they've come back - empty otherwise.
    pub(crate) fn begin_marks(&mut self) -> Vec<(String, f64)> {
        let Some(marks) = self.marks.as_mut() else { return Vec::new() };
        let mut steps = Vec::new();
        if marks.state.load(Ordering::Acquire) == READY {
            {
                let data = marks.readback.slice(..).get_mapped_range();
                let ticks: &[u64] = bytemuck::cast_slice(&data);
                // Each step runs from the mark before it to its own.
                for (index, name) in marks.reading.iter().enumerate().skip(1) {
                    let took = ticks[index].saturating_sub(ticks[index - 1]) as f64 * marks.period as f64 / 1.0e6;
                    steps.push((name.clone(), took));
                }
            }
            marks.readback.unmap();
            marks.state.store(IDLE, Ordering::Release);
        }
        marks.active = crate::core::tooling::profile::is_enabled() && marks.state.load(Ordering::Acquire) == IDLE;
        marks.names.clear();
        steps
    }

    /// The end of the step `name` (the first mark of a frame only starts the
    /// clock).
    pub(crate) fn mark(&mut self, encoder: &mut wgpu::CommandEncoder, name: impl FnOnce() -> String) {
        let Some(marks) = self.marks.as_mut().filter(|marks| marks.active && marks.names.len() < MARKS as usize) else { return };
        encoder.write_timestamp(&marks.set, marks.names.len() as u32);
        marks.names.push(name());
    }

    /// Like `resolve`, for the marks.
    pub(crate) fn resolve_marks(&mut self, encoder: &mut wgpu::CommandEncoder) -> bool {
        let Some(marks) = self.marks.as_mut().filter(|marks| marks.active && marks.names.len() > 1) else { return false };
        encoder.resolve_query_set(&marks.set, 0..marks.names.len() as u32, &marks.resolve, 0);
        encoder.copy_buffer_to_buffer(&marks.resolve, 0, &marks.readback, 0, marks.resolve.size());
        marks.reading = std::mem::take(&mut marks.names);
        true
    }

    pub(crate) fn after_submit_marks(&mut self) {
        let Some(marks) = self.marks.as_mut() else { return };
        marks.state.store(PENDING, Ordering::Release);
        let state = marks.state.clone();
        marks.readback.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            state.store(if result.is_ok() { READY } else { IDLE }, Ordering::Release);
        });
    }

    /// Starts a frame: the times of an earlier one, in ms per span (None for
    /// a span it didn't run), if they've come back - and whether this one is
    /// measured (only while measuring, see profile::is_enabled).
    pub(crate) fn begin_frame(&mut self, device: &wgpu::Device) -> Option<[Option<f64>; SPANS]> {
        let queries = self.queries.as_mut()?;
        let _ = device.poll(wgpu::PollType::Poll);
        let mut times = None;
        if queries.state.load(Ordering::Acquire) == READY {
            {
                let data = queries.readback.slice(..).get_mapped_range();
                let ticks: &[u64] = bytemuck::cast_slice(&data);
                times = Some(std::array::from_fn(|span| {
                    let (start, end) = (ticks[span * 2], ticks[span * 2 + 1]);
                    (queries.reading & (1 << span) != 0 && end > start).then(|| (end - start) as f64 * queries.period as f64 / 1.0e6)
                }));
            }
            queries.readback.unmap();
            queries.state.store(IDLE, Ordering::Release);
        }
        queries.active = crate::core::tooling::profile::is_enabled() && queries.state.load(Ordering::Acquire) == IDLE;
        queries.written.set(0);
        times
    }

    fn writes(&self, span: Span) -> Option<(&wgpu::QuerySet, u32)> {
        let queries = self.queries.as_ref().filter(|queries| queries.active)?;
        queries.written.set(queries.written.get() | 1 << span as u32);
        Some((&queries.set, span as u32 * 2))
    }

    /// `span` wasn't run after all, though its timestamps were asked for.
    pub(crate) fn unmark(&self, span: Span) {
        if let Some(queries) = &self.queries {
            queries.written.set(queries.written.get() & !(1 << span as u32));
        }
    }

    /// For a render pass's `timestamp_writes` - timing it as `span`.
    pub(crate) fn render_pass(&self, span: Span) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        self.writes(span).map(|(query_set, first)| wgpu::RenderPassTimestampWrites { query_set, beginning_of_pass_write_index: Some(first), end_of_pass_write_index: Some(first + 1) })
    }

    /// For two compute passes' `timestamp_writes` - timing `span` from the
    /// start of the first to the end of the second.
    pub(crate) fn compute_passes(&self, span: Span) -> Option<(wgpu::ComputePassTimestampWrites<'_>, wgpu::ComputePassTimestampWrites<'_>)> {
        self.writes(span).map(|(query_set, first)| (
            wgpu::ComputePassTimestampWrites { query_set, beginning_of_pass_write_index: Some(first), end_of_pass_write_index: None },
            wgpu::ComputePassTimestampWrites { query_set, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(first + 1) },
        ))
    }

    /// Before the frame's encoder is finished: its times, to be read back.
    /// Whether there were any (`after_submit` then sends for them).
    pub(crate) fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) -> bool {
        let Some(queries) = self.queries.as_mut().filter(|queries| queries.active && queries.written.get() != 0) else { return false };
        encoder.resolve_query_set(&queries.set, 0..(SPANS * 2) as u32, &queries.resolve, 0);
        encoder.copy_buffer_to_buffer(&queries.resolve, 0, &queries.readback, 0, queries.resolve.size());
        queries.reading = queries.written.get();
        true
    }

    /// Once the frame's submitted, if `resolve` said there were times.
    pub(crate) fn after_submit(&mut self) {
        let Some(queries) = self.queries.as_mut() else { return };
        queries.state.store(PENDING, Ordering::Release);
        let state = queries.state.clone();
        queries.readback.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            state.store(if result.is_ok() { READY } else { IDLE }, Ordering::Release);
        });
    }
}
