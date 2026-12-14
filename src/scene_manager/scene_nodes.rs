use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use crate::core::app::App;
use crate::world3d::camera::handler::SceneCameras;

use nalgebra::{UnitQuaternion, Vector3};


use super::node::Node;
use super::node::node::parent_generation;
use super::scene_access::{SceneAccess, SceneChanges};
use super::node::properties::{LookAt, Parent, Space, Transform3D};

/// How deep a chain of parents is followed before it's taken for a loop.
const MAX_DEPTH: usize = 64;

/// Every spawned `Node` in a scene, kept flat by id - no node owns another.
/// The hierarchy is a `Parent` property on each child (see `Node::with_child`)
/// instead of literal nesting: a flat map lets any node be reached by id and
/// two nodes be mutated independently, which nested ownership would fight.
/// `resolve_hierarchy` is what makes children follow their parents.
///
/// `spawn`/`update`/`fixed_update` all take `&mut App` now, to hand down to
/// `Behavior`'s hooks (see that trait's own doc comment on why) - which means
/// this type can no longer be unit-tested on its own the way it originally
/// was: `App` needs a live window/GPU context to construct, not something a
/// unit test can reasonably spin up. The behavior-dispatch tests that used to
/// live in this file (duplicate-id guard, on_spawn/update/fixed_update call
/// counts) were removed for that reason, not because the behavior they
/// covered stopped mattering.
#[derive(Default)]
pub struct SceneNodes {
    nodes: HashMap<String, Node>,
    /// Each node's children by its id, so finding them isn't a look at every
    /// node - see `ChildIndex`.
    children: Mutex<Option<ChildIndex>>,
    /// The nodes whose materials may have changed since they were last
    /// looked at: synced because they changed, given an instance, or taken
    /// out (see `take_touched`, docs/change_tracking.md).
    touched: HashSet<String>,
}

/// Who's whose child: made when first asked for, kept in step as nodes come
/// and go, and made again once any node's `Parent` may have changed (see
/// node::parent_generation).
struct ChildIndex {
    generation: u64,
    by_parent: HashMap<String, HashSet<String>>,
}

impl SceneNodes {
    pub fn new() -> Self {
        SceneNodes::default()
    }

    /// `look` given the child index, made again first if it's out of date.
    fn with_children<R>(&self, look: impl FnOnce(&HashMap<String, HashSet<String>>) -> R) -> R {
        let mut index = self.children.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let generation = parent_generation();
        if index.as_ref().is_none_or(|index| index.generation != generation) {
            let mut by_parent: HashMap<String, HashSet<String>> = HashMap::new();
            for node in self.nodes.values() {
                if let Some(parent) = node.get_property::<Parent>() {
                    by_parent.entry(parent.id.clone()).or_default().insert(node.id.clone());
                }
            }
            *index = Some(ChildIndex { generation, by_parent });
        }
        look(&index.as_ref().expect("just made").by_parent)
    }

    /// `node` (just put in) into the child index, if there's one up to date -
    /// listed once even if it was already (a node taken out a moment to run
    /// its behaviors isn't taken out of the index for it).
    fn index_added(&mut self, id: &str) {
        let index = self.children.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(current) = index.as_mut().filter(|index| index.generation == parent_generation()) else {
            *index = None;
            return;
        };
        if let Some(parent) = self.nodes.get(id).and_then(|node| node.get_property::<Parent>()) {
            current.by_parent.entry(parent.id.clone()).or_default().insert(id.to_owned());
        }
    }

    /// `node` (just taken out) out of the child index. Its own children
    /// stay listed under it: they still name it as their parent.
    fn index_removed(&mut self, node: &Node) {
        let index = self.children.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(current) = index.as_mut().filter(|index| index.generation == parent_generation()) else {
            *index = None;
            return;
        };
        if let Some(parent) = node.get_property::<Parent>() {
            if let Some(siblings) = current.by_parent.get_mut(&parent.id) {
                siblings.remove(&node.id);
            }
        }
    }

    /// Inserts `node`, refusing to silently overwrite an existing id - a
    /// duplicate id is almost always an authoring bug (every lookup here
    /// treats id as the unique address for that node), so this is loud about
    /// it instead of letting one node quietly clobber another.
    ///
    /// Its behaviors' `on_spawn` runs first; what they spawn or despawn is
    /// added to `changes`, for the scene to do afterwards.
    pub(crate) fn spawn(&mut self, mut node: Node, cameras: &mut SceneCameras, app: &mut App, changes: &mut SceneChanges) -> Result<(), String> {
        if self.nodes.contains_key(&node.id) {
            let message = format!("scene already has a node named '{}' - refusing to overwrite it", node.id);
            eprintln!("{message}");
            return Err(message);
        }

        node.run_on_spawn(&mut SceneAccess::new(self, cameras, changes), app);
        let id = node.id.clone();
        self.nodes.insert(id.clone(), node);
        self.index_added(&id);
        Ok(())
    }

    /// Inserts `node` without running its behaviors' `on_spawn` - for a
    /// scene being built, which runs them when it starts.
    pub(crate) fn insert(&mut self, node: Node) -> Result<(), String> {
        if self.nodes.contains_key(&node.id) {
            let message = format!("scene already has a node named '{}' - refusing to overwrite it", node.id);
            eprintln!("{message}");
            return Err(message);
        }
        let id = node.id.clone();
        self.nodes.insert(id.clone(), node);
        self.index_added(&id);
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Node> {
        self.nodes.get(id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.nodes.get_mut(id)
    }

    pub fn remove(&mut self, id: &str) -> Option<Node> {
        let node = self.nodes.remove(id)?;
        self.index_removed(&node);
        self.touched.insert(id.to_owned());
        Some(node)
    }

    /// Marks node `id`'s materials as possibly changed - see `take_touched`.
    pub(crate) fn touch(&mut self, id: &str) {
        self.touched.insert(id.to_owned());
    }

    /// The nodes whose materials may have changed since this was last asked
    /// (some may be gone) - and from now on, none.
    pub(crate) fn take_touched(&mut self) -> HashSet<String> {
        std::mem::take(&mut self.touched)
    }

    /// Puts back a node taken out with `remove` to be worked on (see
    /// `App::with_layer_node`) - unlike `spawn`, its behaviors' `on_spawn`
    /// doesn't run again.
    pub(crate) fn put_back(&mut self, node: Node) {
        let id = node.id.clone();
        self.nodes.insert(id.clone(), node);
        self.index_added(&id);
    }

    /// Drops every spawned node - a scene-reset step (see `App::run`), so a
    /// node/behavior spawned by one scene (e.g. `sandbox`'s `Camera`) doesn't
    /// keep getting `update`/`fixed_update` calls after switching to a scene
    /// that never spawned it. No `on_despawn` hook exists on `Behavior` yet,
    /// so anything a behavior did outside its own node on spawn (`Camera`
    /// registering itself with `cameras`, hiding the cursor) isn't
    /// automatically undone here - only the node/behavior itself goes away.
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.touched.clear();
        *self.children.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub fn iter(&self) -> impl Iterator<Item = &Node> {
        self.nodes.values()
    }

    /// The ids of `id`'s direct children (nodes whose `Parent` is it).
    pub fn children_of(&self, id: &str) -> Vec<String> {
        self.with_children(|children| children.get(id).map(|children| children.iter().cloned().collect()).unwrap_or_default())
    }

    /// `id`'s children, their children and so on - deepest last.
    pub fn descendants_of(&self, id: &str) -> Vec<String> {
        self.with_children(|children| {
            let mut found = Vec::new();
            // Each once, even in a loop of parents.
            let mut seen = HashSet::new();
            let mut next = vec![id.to_owned()];
            while let Some(current) = next.pop() {
                for child in children.get(&current).into_iter().flatten() {
                    if seen.insert(child.clone()) {
                        next.push(child.clone());
                        found.push(child.clone());
                    }
                }
            }
            found
        })
    }

    /// Where `id` is in the world - its `Transform3D` (identity for a node
    /// without one, like a pure logic node).
    pub fn world_transform(&self, id: &str) -> Option<Transform3D> {
        let node = self.nodes.get(id)?;
        Some(node.transform_3d().copied().unwrap_or_default())
    }

    /// How many parents up `id` goes (0 for a node with none). A chain that
    /// loops back on itself stops at MAX_DEPTH.
    fn depth(&self, id: &str) -> usize {
        let mut depth = 0;
        let mut current = id;
        while let Some(parent) = self.nodes.get(current).and_then(|node| node.get_property::<Parent>()) {
            depth += 1;
            if depth >= MAX_DEPTH {
                break;
            }
            current = &parent.id;
        }
        depth
    }

    /// Places every `Local` child where its parent now is plus its offset,
    /// then turns every `LookAt` node to face its target - parents before
    /// their children, so a whole chain follows in the same frame. Called
    /// every frame by `App::run`, after everything that moves nodes
    /// (physics, behaviors, animation) and before the renderer and the
    /// cameras read them.
    pub fn resolve_hierarchy(&mut self) {
        let mut order: Vec<(usize, String)> = self.nodes.values()
            .filter(|node| {
                let follows = node.get_property::<Parent>().is_some_and(|parent| parent.space == Space::Local)
                    && !crate::scene_manager::physics_bridge::moved_by_physics(node);
                follows || node.get_property::<LookAt>().is_some()
            })
            .map(|node| (self.depth(&node.id), node.id.clone()))
            .collect();
        if order.is_empty() {
            return;
        }
        order.sort();

        for (_, id) in order {
            let Some(node) = self.nodes.get(&id) else { continue };
            // A 2D node isn't placed in the 3D world - it follows a 2D parent
            // on the plane.
            if node.transform_2d().is_some() {
                let parent = node.get_property::<Parent>().filter(|parent| parent.space == Space::Local);
                let placed = parent.and_then(|parent| Some(self.nodes.get(&parent.id)?.transform_2d()?.compose(&parent.local_2d, parent.inherit_rotation)));
                if let (Some(placed), Some(transform)) = (placed, self.nodes.get_mut(&id).and_then(|node| node.transform_2d_mut())) {
                    *transform = placed;
                }
                continue;
            }
            let parent = node.get_property::<Parent>().filter(|parent| parent.space == Space::Local && !crate::scene_manager::physics_bridge::moved_by_physics(node)).cloned();
            let look_at = node.get_property::<LookAt>().map(|look_at| look_at.target.clone());

            let mut world = node.transform_3d().copied().unwrap_or_default();
            if let Some(parent) = parent {
                // A parent that's gone leaves the child where it last was.
                if let Some(parent_world) = self.world_transform(&parent.id) {
                    world = parent_world.compose(&parent.local, parent.inherit_rotation);
                }
            }
            if let Some(target) = look_at.and_then(|target| self.world_transform(&target)) {
                if let Some(rotation) = facing(target.position - world.position) {
                    world.rotation = rotation;
                }
            }
            // Written over the node's own transform - not a new one put on
            // in its place every frame - and only when it moved, so a child
            // of a still parent stays unchanged (see docs/change_tracking.md).
            if let Some(node) = self.nodes.get_mut(&id) {
                let same = node.transform_3d().is_some_and(|transform| transform.position == world.position && transform.rotation == world.rotation && transform.scale == world.scale);
                if same {
                    continue;
                }
                match node.transform_3d_mut() {
                    Some(transform) => *transform = world,
                    None => node.set_property(world),
                }
            }
        }
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Node> {
        self.nodes.values_mut()
    }

    /// Runs every node's attached behaviors' `update` - called once per
    /// rendered frame from `App::run`. What they spawn or despawn is added
    /// to `changes`, for the scene to do once they've all run.
    pub(crate) fn update(&mut self, cameras: &mut SceneCameras, app: &mut App, changes: &mut SceneChanges) {
        self.run_behaviors(cameras, app, changes, |node, scene, app| node.run_update(scene, app));
    }

    /// Runs `run` on every node that has behaviors - each taken out of the
    /// map while it runs, so its behaviors can be handed both the node and
    /// everything else in the scene (see `SceneAccess`), then put back.
    fn run_behaviors(&mut self, cameras: &mut SceneCameras, app: &mut App, changes: &mut SceneChanges, mut run: impl FnMut(&mut Node, &mut SceneAccess, &mut App)) {
        let ids: Vec<String> = self.nodes.values().filter(|node| node.has_behaviors()).map(|node| node.id.clone()).collect();
        for id in ids {
            let Some(mut node) = self.nodes.remove(&id) else { continue };
            run(&mut node, &mut SceneAccess::new(self, cameras, changes), app);
            self.nodes.insert(id.clone(), node);
            // Back in the index, if it was made again while it was out.
            self.index_added(&id);
        }
    }

    /// Runs every node's attached behaviors' `fixed_update` - once per
    /// physics step (see `Behavior::fixed_update`).
    pub(crate) fn fixed_update(&mut self, cameras: &mut SceneCameras, app: &mut App, changes: &mut SceneChanges) {
        self.run_behaviors(cameras, app, changes, |node, scene, app| node.run_fixed_update(scene, app));
    }

    /// Hands each of `events` to its sensor node's behaviors
    /// (`on_sensor_enter`/`on_sensor_exit`) - right after the physics step
    /// they came from.
    pub(crate) fn sensor_events(&mut self, events: &[crate::physics::SensorEvent], cameras: &mut SceneCameras, app: &mut App, changes: &mut SceneChanges) {
        for event in events {
            if !self.nodes.get(&event.sensor).is_some_and(Node::has_behaviors) {
                continue;
            }
            let Some(mut node) = self.nodes.remove(&event.sensor) else { continue };
            node.run_sensor_event(event, &mut SceneAccess::new(self, cameras, changes), app);
            self.nodes.insert(event.sensor.clone(), node);
            self.index_added(&event.sensor);
        }
    }

    /// Runs every node's attached behaviors' `on_origin_shift` - right after
    /// the floating origin moved the world by `shift` (see `WorldOrigin`).
    pub(crate) fn origin_shift(&mut self, cameras: &mut SceneCameras, app: &mut App, changes: &mut SceneChanges, shift: Vector3<f32>) {
        self.run_behaviors(cameras, app, changes, |node, scene, app| node.run_origin_shift(scene, app, shift));
    }

    /// Moves every node in the 3D world by `shift` - its `Transform3D`, and
    /// the fixed world points its `Line`s end at. Nodes on the 2D plane stay.
    /// A `Local` child moves with the rest (its offset from its parent
    /// stays), so it's right before the hierarchy is resolved again too.
    pub(crate) fn shift_origin(&mut self, shift: Vector3<f32>) {
        for node in self.nodes.values_mut() {
            if node.transform_2d().is_some() {
                continue;
            }
            let Some(transform) = node.transform_3d_mut() else { continue };
            transform.position += shift;
            if let Some(line) = node.get_property_mut::<crate::scene_manager::node::properties::Line>() {
                line.shift_world_points(shift);
            }
        }
    }
}

/// The id a child given to `parent` with `Node::with_child` is spawned
/// under: "left_wing" under "plane" is "plane/left_wing" (and a child of
/// that, "plane/left_wing/light"). Set once, when it spawns - a node given
/// a new parent later keeps its id.
pub fn child_id(parent: &str, name: &str) -> String {
    format!("{parent}/{name}")
}

/// The rotation that points -Z (forward) along `direction` with +Y as near
/// up as it gets - `None` for no direction at all.
pub fn facing(direction: Vector3<f32>) -> Option<UnitQuaternion<f32>> {
    let direction = direction.try_normalize(1e-6)?;
    // Straight up or down: any heading will do, Z is as good as any.
    let up = if direction.y.abs() > 0.999 { Vector3::z() } else { Vector3::y() };
    // face_towards turns +Z along what it's given: turned the other way,
    // -Z (forward) points along `direction` and +X ends up on its right.
    Some(UnitQuaternion::face_towards(&-direction, &up))
}

/// The rotation that points a model's front - its +Z, glTF's - along
/// `direction` with +Y as near up as it gets: `facing` for a model (a jet,
/// a missile) rather than a camera or a light. Godot's `use_model_front`.
pub fn model_facing(direction: Vector3<f32>) -> Option<UnitQuaternion<f32>> {
    let direction = direction.try_normalize(1e-6)?;
    let up = if direction.y.abs() > 0.999 { Vector3::z() } else { Vector3::y() };
    Some(UnitQuaternion::face_towards(&direction, &up))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_manager::node::properties::Transform2D;

    fn child_of(id: &str, parent: &str) -> Node {
        Node::new(id).with_property(Parent {
            id: parent.to_owned(),
            space: Space::Local,
            local: Transform3D::default(),
            local_2d: Transform2D::default(),
            inherit_rotation: true,
        })
    }

    fn sorted(mut ids: Vec<String>) -> Vec<String> {
        ids.sort();
        ids
    }

    #[test]
    fn the_child_index_follows_nodes_and_parents() {
        let mut nodes = SceneNodes::new();
        nodes.insert(Node::new("root")).unwrap();
        nodes.insert(child_of("a", "root")).unwrap();
        nodes.insert(child_of("b", "root")).unwrap();
        nodes.insert(child_of("a1", "a")).unwrap();
        assert_eq!(sorted(nodes.descendants_of("root")), ["a", "a1", "b"]);

        // Kept in step as nodes come and go, the index already made.
        nodes.insert(child_of("b1", "b")).unwrap();
        nodes.remove("a");
        assert_eq!(sorted(nodes.children_of("root")), ["b"]);
        assert_eq!(sorted(nodes.descendants_of("root")), ["b", "b1"]);
        // A removed node's children still name it.
        assert_eq!(nodes.children_of("a"), ["a1"]);

        // A parent changed on a node already in: made again.
        nodes.get_mut("b1").unwrap().get_property_mut::<Parent>().unwrap().id = "root".to_owned();
        assert_eq!(sorted(nodes.children_of("root")), ["b", "b1"]);
        assert!(nodes.children_of("b").is_empty());
        nodes.get_mut("b").unwrap().remove_property::<Parent>();
        assert_eq!(nodes.children_of("root"), ["b1"]);
    }

    #[test]
    fn a_loop_of_parents_lists_each_once() {
        let mut nodes = SceneNodes::new();
        nodes.insert(child_of("x", "y")).unwrap();
        nodes.insert(child_of("y", "x")).unwrap();
        assert_eq!(sorted(nodes.descendants_of("x")), ["x", "y"]);
    }
}
