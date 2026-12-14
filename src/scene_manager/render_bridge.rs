//! From a node's `Mesh` or `Model` to the renderer's instances. One node can
//! draw several: a model's file is one instance (under the node's id), each
//! of its parts another (under "node#part"). See docs/meshes_and_models.md.

use std::borrow::Cow;
use std::collections::HashSet;
use std::hash::Hasher;


use crate::core::app::App;
use crate::asset_manager::models::{self, DoubleSidedMeshes, ModelSource};
use crate::world3d::instance_management::{create_instance_buffer, instance_capacity, InstanceData, InstanceRaw, MeshMaterials, ModelDataInstance};
use crate::world3d::models::model::object_name as loaded_object_name;
use crate::common::hash::hash_floats;
use crate::core::shader_library::STANDARD;

use super::node::properties::{Material, Mesh, Model, Transform3D};
use super::node::Node;
use super::scene::Scene;

/// One instance a node draws.
pub(crate) struct Draw<'a> {
    /// Its key in `SceneContent::renderizable_instances`.
    pub(crate) id: String,
    pub(crate) source: ModelSource,
    pub(crate) double_sided: Cow<'a, DoubleSidedMeshes>,
    pub(crate) variant: Option<Cow<'a, str>>,
    /// Where it sits relative to its node.
    pub(crate) local: Transform3D,
    pub(crate) material: Option<Cow<'a, Material>>,
    pub(crate) casts_shadows: bool,
    pub(crate) receives_shadows: bool,
}

impl Draw<'_> {
    /// What its loaded copy is kept under.
    pub(crate) fn model_ref(&self) -> String {
        models::variant_key(&self.source.key(), self.variant.as_deref())
    }

    pub(crate) fn material_key(&self) -> String {
        self.material.as_ref().map_or_else(|| STANDARD.to_owned(), |material| material.key(&self.id))
    }

    /// Its meshes' own material instances (see `Material::meshes`), sorted
    /// by mesh name.
    pub(crate) fn mesh_material_keys(&self) -> Vec<(String, String)> {
        let Some(material) = &self.material else { return Vec::new() };
        material.meshes.iter().map(|(mesh, mesh_material)| (mesh.clone(), mesh_material.mesh_key(&self.id, mesh))).collect()
    }
}

pub(crate) fn has_drawable(node: &Node) -> bool {
    node.get_property::<Mesh>().is_some() || node.get_property::<Model>().is_some()
}

/// Everything `node` draws - nothing for a hidden part.
pub(crate) fn draws(node: &Node) -> Vec<Draw<'_>> {
    let mut draws = Vec::new();
    if let Some(mesh) = node.get_property::<Mesh>() {
        if let Some(draw) = mesh_draw(node.id.clone(), mesh, &Transform3D::default(), None, true, true) {
            draws.push(draw);
        }
    }
    if let Some(model) = node.get_property::<Model>() {
        draws.extend(model_draws(&node.id, model));
    }
    draws
}

/// Everything `model` draws, on a node `id`.
pub(crate) fn model_draws<'a>(id: &str, model: &'a Model) -> Vec<Draw<'a>> {
    let mut draws = Vec::new();
    if let Some((source, double_sided, variant, material)) = model.file_draw(id) {
        draws.push(Draw {
            id: id.to_owned(),
            source,
            double_sided: Cow::Borrowed(double_sided),
            variant,
            local: model.transform,
            material,
            casts_shadows: model.casts_shadows,
            receives_shadows: model.receives_shadows,
        });
    }
    for (name, mesh) in model.parts() {
        let part_id = format!("{id}#{name}");
        if let Some(draw) = mesh_draw(part_id, mesh, &model.transform, model.material.as_ref(), model.casts_shadows, model.receives_shadows) {
            draws.push(draw);
        }
    }
    draws
}

fn mesh_draw<'a>(id: String, mesh: &'a Mesh, within: &Transform3D, fallback: Option<&'a Material>, casts: bool, receives: bool) -> Option<Draw<'a>> {
    if !mesh.visible {
        return None;
    }
    let (source, geometry_scale) = mesh.geometry();
    let own = Transform3D { scale: mesh.transform.scale.component_mul(&geometry_scale), ..mesh.transform };
    Some(Draw {
        id,
        source,
        double_sided: Cow::Owned(DoubleSidedMeshes::None),
        variant: None,
        local: place(within, &own),
        material: mesh.material.as_ref().or(fallback).map(Cow::Borrowed),
        casts_shadows: casts && mesh.casts_shadows,
        receives_shadows: receives && mesh.receives_shadows,
    })
}

/// `local` placed inside `outer` - moved, turned and scaled by it.
pub(crate) fn place(outer: &Transform3D, local: &Transform3D) -> Transform3D {
    Transform3D {
        position: outer.position + outer.rotation * local.position.component_mul(&outer.scale),
        rotation: outer.rotation * local.rotation,
        scale: outer.scale.component_mul(&local.scale),
    }
}

/// Takes all of node `id`'s instances off the renderer. Their models stay
/// loaded; the shared instance buffers keep their size, only the counts drop.
pub fn unregister_model(scene: &mut Scene, app: &mut App, id: &str) {
    let ids = scene.content.instances_of.get(id).cloned().unwrap_or_default();
    for instance_id in ids {
        unregister_instance(scene, app, &instance_id);
    }
}

fn unregister_instance(scene: &mut Scene, app: &mut App, instance_id: &str) {
    let Some(removed) = scene.content.renderizable_instances.remove(instance_id) else { return };
    forget_instance(scene, &removed.node, instance_id);
    if let Some(model) = app.assets.models.drawn.get_mut(&removed.model_ref) {
        model.instance_count = model.instance_count.saturating_sub(1);
        model.release_pose_slot(instance_id);
        model.instance_ids.remove(instance_id);
        model.instances_changed = true;
    }
}

/// `instance` out of `node`'s list in `SceneContent::instances_of`.
fn forget_instance(scene: &mut Scene, node: &str, instance: &str) {
    if let Some(instances) = scene.content.instances_of.get_mut(node) {
        instances.retain(|id| id != instance);
        if instances.is_empty() {
            scene.content.instances_of.remove(node);
        }
    }
}

/// Puts every instance node `id` draws on the renderer.
pub fn register_static_model(scene: &mut Scene, app: &mut App, id: &str) -> Result<(), String> {
    let node = scene.content.nodes.get(id).ok_or_else(|| format!("no node named '{id}' to register"))?;
    let transform = *node.transform_3d().ok_or_else(|| format!("node '{id}' has no Transform3D property"))?;
    let pending: Vec<Pending> = draws(node).iter().map(|draw| Pending::of(draw, &transform, id, app)).collect();
    let mut errors = Vec::new();
    for pending in pending {
        if let Err(error) = register_instance(scene, app, pending) {
            errors.push(error);
        }
    }
    // Its file's meshes, there to change from now on (see Model::mesh_mut).
    if let Some(node) = scene.content.nodes.get_mut(id) {
        read_file_meshes(node, app);
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
}

/// The file's meshes of `node`'s model, read from its loaded copy - once
/// it's loaded, if they haven't been yet.
fn read_file_meshes(node: &mut Node, app: &App) {
    let Some(model) = node.get_property_mut::<Model>().filter(|model| model.needs_meshes()) else { return };
    let Some(key) = model.file_key() else { return };
    let cache = &app.assets.models;
    if let Some(loaded) = cache.drawn.get(&key).map(|instanced| &instanced.model).or_else(|| cache.idle.get(&key)) {
        model.read_meshes(loaded);
    }
}

/// Every model whose file meshes a behaviour changed (see Model::mesh_mut):
/// those meshes - where they sit, and whether they're drawn - into the
/// node's pose in its file's shared copy (see docs/instanced_parts.md), or
/// onto its own copy of the file.
fn apply_file_meshes(scene: &Scene, app: &mut App) {
    let queue = &app.gpu.queue;
    let device = &app.gpu.device;
    let drawn = &mut app.assets.models.drawn;
    let now = std::time::Instant::now();
    for node in scene.content.nodes.iter() {
        let Some(model) = node.get_property::<Model>() else { continue };
        if model.has_own_pose() {
            // Its file's instance is under the node's own id (see model_draws).
            let Some(instance) = scene.content.renderizable_instances.get(&node.id) else { continue };
            let Some(shared) = drawn.get_mut(&instance.model_ref) else { continue };
            write_own_pose(shared, &node.id, model, device, queue, now);
            continue;
        }
        let Some(key) = model.own_copy_key(&node.id) else { continue };
        let Some(copy) = drawn.get_mut(&key) else { continue };
        for (mesh_key, mesh) in copy.model.mesh_lists.values_mut().flat_map(|meshes| meshes.iter_mut()) {
            let Some(own) = model.mesh(loaded_object_name(mesh_key)) else { continue };
            mesh.change_transform(queue, own.transform);
            mesh.visible = own.visible;
        }
    }
}

/// Node `node`'s meshes (`model`'s) into its pose in `shared`, its file's
/// copy - written only when they've changed. A hidden one is shrunk to
/// nothing: its triangles all land on one point.
fn write_own_pose(shared: &mut ModelDataInstance, node: &str, model: &Model, device: &wgpu::Device, queue: &wgpu::Queue, now: std::time::Instant) {
    let part_count = shared.model.part_count as usize;
    let mut matrices = vec![[[0.0f32; 4]; 4]; part_count];
    for (mesh_key, mesh) in shared.model.mesh_lists.values().flat_map(|meshes| meshes.iter()) {
        let Some(entry) = matrices.get_mut(mesh.part.index as usize) else { continue };
        *entry = match model.mesh(loaded_object_name(mesh_key)) {
            Some(own) if own.visible => own.transform.matrix().into(),
            Some(_) => [[0.0; 4]; 4],
            None => mesh.transform.matrix().into(),
        };
    }
    let pose = shared.pose_slot(node).pose;
    if shared.model.ensure_poses(device, queue, pose + 1) {
        // Its meshes' bind groups are new: drawn again from them (see
        // ModelDataInstance::stamp) - and every pose written again.
        shared.stamp = ModelDataInstance::new_stamp();
        for slot in shared.pose_slots.values_mut() {
            slot.written.clear();
        }
    }
    let Some(slot) = shared.pose_slots.get_mut(node) else { return };
    if slot.written != matrices {
        let mut hasher = rustc_hash::FxHasher::default();
        hash_floats(bytemuck::cast_slice(&matrices), &mut hasher);
        slot.held.update(hasher.finish(), now);
        shared.model.write_pose(queue, pose, &matrices);
        slot.written = matrices;
    }
}

/// Every frame: each drawn instance of a node whose Transform3D, Model or
/// Mesh may have changed (see `Node::take_draw_changed`) onto its node's
/// current transform, material and shadows - and a part added, removed,
/// hidden or shown put on or taken off the renderer. A model whose file
/// meshes were changed moves onto a copy of the file of its own, and gets
/// them put on it. A node nothing changed on is skipped. See
/// docs/change_tracking.md.
pub(crate) fn sync_instances(scene: &mut Scene, app: &mut App) {
    // The nodes looked at this frame.
    let mut changed: Vec<String> = Vec::new();
    for node in scene.content.nodes.iter_mut() {
        // Its file's meshes, once its model has loaded - which changes it.
        if node.get_property::<Model>().is_some_and(Model::needs_meshes) {
            read_file_meshes(node, app);
        }
        if !node.take_draw_changed() {
            continue;
        }
        if let Some(model) = node.get_property_mut::<Model>() {
            model.check_own_copy();
        }
        // Handing the model out above marked it again.
        node.take_draw_changed();
        changed.push(node.id.clone());
    }
    // What they draw with too (see App::place_materials).
    for id in &changed {
        scene.content.nodes.touch(id);
    }
    let mut added = Vec::new();
    let mut gone = Vec::new();
    {
        let content = &mut scene.content;
        let mut drawn_now: HashSet<String> = HashSet::new();
        for id in &changed {
            let Some(node) = content.nodes.get(id) else { continue };
            let Some(transform) = node.transform_3d() else { continue };
            if !has_drawable(node) {
                continue;
            }
            let draws = draws(node);
            drawn_now.clear();
            for draw in &draws {
                match content.renderizable_instances.get_mut(&draw.id) {
                    Some(instance) => {
                        if let Some(model) = app.assets.models.drawn.get_mut(&instance.model_ref) {
                            model.instances_changed = true;
                        }
                        instance.transform = place(transform, &draw.local);
                        instance.casts_shadows = draw.casts_shadows;
                        instance.receives_shadows = draw.receives_shadows;
                        let key = draw.material_key();
                        if instance.material != key {
                            instance.material = key;
                        }
                        let meshes = draw.mesh_material_keys();
                        if *instance.mesh_materials != *meshes {
                            instance.mesh_materials = MeshMaterials::from(meshes);
                        }
                        let model_ref = draw.model_ref();
                        if instance.model_ref != model_ref {
                            gone.push(draw.id.clone());
                            added.push(Pending::of(draw, transform, &node.id, app));
                        }
                    }
                    None => added.push(Pending::of(draw, transform, &node.id, app)),
                }
            }
            drawn_now.extend(draws.into_iter().map(|draw| draw.id));
            // Its instances that it doesn't draw any more.
            for instance_id in content.instances_of.get(id).into_iter().flatten() {
                if !drawn_now.contains(instance_id) {
                    gone.push(instance_id.clone());
                }
            }
        }
    }
    for instance_id in gone {
        unregister_instance(scene, app, &instance_id);
    }
    for pending in added {
        let node = pending.node.clone();
        if let Err(error) = register_instance(scene, app, pending) {
            eprintln!("{error}");
            // Tried again next frame, as before there were change flags.
            if let Some(node) = scene.content.nodes.get_mut(&node) {
                node.mark_draw_changed();
            }
        }
    }
    apply_file_meshes(scene, app);
}

/// An instance to put on the renderer, with what loading its model takes.
struct Pending {
    node: String,
    instance: String,
    data: InstanceData,
    variant: Option<String>,
    load: Result<models::ModelLoad, String>,
}

impl Pending {
    fn of(draw: &Draw, node_transform: &Transform3D, node: &str, app: &App) -> Self {
        Self {
            node: node.to_owned(),
            instance: draw.id.clone(),
            data: InstanceData {
                transform: place(node_transform, &draw.local),
                model_ref: draw.model_ref(),
                node: node.to_owned(),
                material: draw.material_key(),
                mesh_materials: MeshMaterials::from(draw.mesh_material_keys()),
                casts_shadows: draw.casts_shadows,
                receives_shadows: draw.receives_shadows,
            },
            variant: draw.variant.as_deref().map(str::to_owned),
            load: app.assets.model_load(&draw.source, &draw.double_sided),
        }
    }
}

/// Puts one instance on the renderer. Its model is normally loaded already -
/// by the scene's loading step, or by another node using it; one nothing
/// loaded yet is loaded here, on the spot (`Scene::will_use` has it loaded
/// with the scene instead).
///
/// The model's instance buffer has spare room: a new instance is written
/// into the next slot. Only when it's full is it made again - twice as big,
/// from all its instances - so adding N costs about N, not N².
fn register_instance(scene: &mut Scene, app: &mut App, pending: Pending) -> Result<(), String> {
    let Pending { node, instance, data, variant, load } = pending;
    let model_ref = data.model_ref.clone();
    let transform = data.transform;
    if !app.assets.models.drawn.contains_key(&model_ref) {
        let mut model = models::load_scene_model(app, &load.map_err(|error| format!("node '{node}': {error}"))?, variant.as_deref())?;
        // A copy of its own: the meshes its Model hides off it.
        if variant.is_some() {
            hide_meshes(scene, &node, &mut model);
        }
        let instance_buffer = create_instance_buffer(&[], 1, &app.gpu.device);
        app.assets.models.drawn.insert(model_ref.clone(), ModelDataInstance::new(model, instance_buffer));
    }

    // Put again in its own place (its node registered twice): not another one.
    let node_id = data.node.clone();
    if let Some(replaced) = scene.content.renderizable_instances.insert(instance.clone(), data) {
        forget_instance(scene, &replaced.node, &instance);
        if let Some(model) = app.assets.models.drawn.get_mut(&replaced.model_ref) {
            model.instance_count = model.instance_count.saturating_sub(1);
            model.instance_ids.remove(&instance);
            model.instances_changed = true;
        }
    }
    scene.content.nodes.touch(&node_id);
    scene.content.instances_of.entry(node_id).or_default().push(instance.clone());

    let Some(model) = app.assets.models.drawn.get_mut(&model_ref) else { return Ok(()) };
    model.instance_count += 1;
    model.instance_ids.insert(instance);
    model.instances_changed = true;
    // Read as a new entry, as when it was rebuilt for every instance (see
    // ModelDataInstance::stamp) - the next frame works its runs out again.
    model.material_ranges.clear();
    model.run_meshes.clear();
    model.shadow_runs.clear();
    model.shown_meshes = 0;
    model.stamp = ModelDataInstance::new_stamp();

    if model.instance_count > instance_capacity(&model.instance_buffer) {
        let instances: Vec<&Transform3D> = scene.content.renderizable_instances.values()
            .filter(|instance| instance.model_ref == model_ref)
            .map(|instance| &instance.transform)
            .collect();
        let capacity = (model.instance_count as usize).next_power_of_two();
        model.instance_buffer = create_instance_buffer(&instances, capacity, &app.gpu.device);
    } else {
        let raw = InstanceRaw::from_transform(&transform);
        let offset = (model.instance_count - 1) as u64 * std::mem::size_of::<InstanceRaw>() as u64;
        app.gpu.queue.write_buffer(&model.instance_buffer, offset, bytemuck::bytes_of(&raw));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use nalgebra::{UnitQuaternion, Vector3};

    use super::*;

    #[test]
    fn a_part_is_placed_inside_its_model() {
        let model = Transform3D {
            position: Vector3::new(1.0, 0.0, 0.0),
            rotation: UnitQuaternion::from_axis_angle(&Vector3::y_axis(), std::f32::consts::FRAC_PI_2),
            scale: Vector3::new(2.0, 2.0, 2.0),
        };
        let part = Transform3D { position: Vector3::z(), ..Default::default() };
        let placed = place(&model, &part);
        assert!((placed.position - Vector3::new(3.0, 0.0, 0.0)).magnitude() < 1e-4);
        assert_eq!(placed.scale, Vector3::new(2.0, 2.0, 2.0));
    }

    #[test]
    fn a_model_draws_its_file_and_each_visible_part() {
        let mut model = Model::file("models/f16.glb").part("pod", Mesh::sphere(1.0)).part("gone", Mesh::cube());
        model.part_mut("gone").unwrap().visible = false;
        let ids: Vec<String> = model_draws("jet", &model).into_iter().map(|draw| draw.id).collect();
        assert_eq!(ids, vec!["jet".to_owned(), "jet#pod".to_owned()]);
    }

    #[test]
    fn mesh_materials_are_each_instances_own() {
        let jet = |lit: f32| Model::file("models/f16.glb")
            .material(Material::shader("paint"))
            .part_material("lamps", Material::shader("lamp").param("lit", lit))
            .part_material("canopy", Material::shader("glass"));
        let keys = |id: &str, model: &Model| model_draws(id, model)[0].mesh_material_keys();
        // Sorted by mesh name; one with values of its own is its node's.
        assert_eq!(keys("a", &jet(1.0)), vec![
            ("canopy".to_owned(), "glass".to_owned()),
            ("lamps".to_owned(), "lamp@a/lamps".to_owned()),
        ]);
        assert_ne!(keys("a", &jet(1.0)), keys("b", &jet(1.0)));
        assert_eq!(model_draws("plain", &Model::file("models/f16.glb"))[0].mesh_material_keys(), vec![]);
    }

    #[test]
    fn a_part_without_a_material_uses_the_models() {
        let model = Model::new()
            .material(Material::shader("metal"))
            .part("body", Mesh::cube())
            .part("glass", Mesh::cube().material(Material::shader("glass")));
        let shaders: Vec<String> = model_draws("car", &model).iter().map(|draw| draw.material.as_ref().unwrap().shader.clone()).collect();
        assert_eq!(shaders, vec!["metal".to_owned(), "glass".to_owned()]);
    }

    #[test]
    fn a_sphere_is_the_unit_one_scaled() {
        let model = Model::from(Mesh::sphere(3.0));
        let draws = model_draws("ball", &model);
        assert_eq!(draws[0].local.scale, Vector3::new(6.0, 6.0, 6.0));
        assert_eq!(draws[0].source, ModelSource::Sphere);
    }
}

/// The meshes node `node`'s `Model` hides (see `Model::hide_meshes`) hidden
/// on `model`, a copy of its file of its own.
fn hide_meshes(scene: &Scene, node: &str, model: &mut crate::world3d::models::model::Model) {
    let Some(hidden) = scene.content.nodes.get(node).and_then(|node| node.get_property::<Model>()).and_then(Model::hidden_meshes) else { return };
    for (key, mesh) in model.mesh_lists.values_mut().flat_map(|meshes| meshes.iter_mut()) {
        if hidden.matches(loaded_object_name(key)) {
            mesh.visible = false;
        }
    }
}
