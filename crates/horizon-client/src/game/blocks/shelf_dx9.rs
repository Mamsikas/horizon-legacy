// game-module-cfg: all(windows, feature = "legacy-d3d9")
//! DX9 shelf and frame models. CPU templates are shared by model and pose. Slots,
//! alignment, facing, camera translation and light remain live every frame.
use super::Game;
use glam::{Mat4, Vec3, Vec4};
use horizon_assets::{
    item_bake::BakedItemModel,
    item_model::{FoilType, ItemModelNode, identifier},
};
use horizon_client::{
    gfx::JoinedFrusta,
    item_render::{self, ItemRenderState, ItemRenderer, LayerGeometry},
    items::ItemStack,
    mesher::Vertex,
    renderer::{ShelfDraw, ShelfTemplate},
};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

type Bounds = (Vec3, Vec3);
const MAX_MODELS: usize = 1024;
const MAX_VERTICES: usize = 4 * 1024 * 1024 / size_of::<Vertex>();

#[derive(Default)]
pub(super) struct Cache {
    pub(super) wall_eye: Option<glam::DVec3>,
    pub(super) defer: bool,
    pub(super) defer_bodies: bool,
    resolved: ResolvedTemplates,
    renderer: Weak<ItemRenderer>,
    atlas: u64,
    nether: bool,
    models: HashMap<Arc<str>, Option<Model>>,
    vertices: usize,
    pub(super) draws: Vec<ShelfDraw>,
    pub(super) frames: FrameTemplates,
    bodies: [Option<Arc<ShelfTemplate>>; 24],
    body_vertices: usize,
}

#[path = "shelf_dx9/walls.rs"]
mod walls;
pub(super) use walls::{Pass, wall_eye};

struct Model {
    bounds: Bounds,
    matrix: Mat4,
    // The original facing angles are distinct even for +180 and -180.
    templates: [Option<Arc<ShelfTemplate>>; 5],
}

// A resolved layer alone cannot establish that its model is constant: a
// compass or a clock could resolve to a different layer on the next frame.
fn plain_stack(renderer: &ItemRenderer, stack: &ItemStack) -> bool {
    stack.extra.is_none() && stack.damage == 0 && stack.count > 0 && renderer.cit.is_none()
}

fn static_matrix(
    renderer: &ItemRenderer,
    stack: &ItemStack,
    item: &ItemRenderState,
) -> Result<Mat4, &'static str> {
    let [layer] = item.layers.as_slice() else {
        return Err("layers");
    };
    if item.animated {
        return Err("animated_or_foil");
    }
    if item.hdr_light != 0 {
        return Err("hdr");
    }
    if !matches!(layer.geometry, LayerGeometry::Quads(_)) {
        return Err("special");
    }
    if !layer.matrix.is_finite() || layer.matrix.row(3) != Vec4::W {
        return Err("matrix");
    }
    let view = item_render::stack_view(stack);
    let components = renderer.models.components_view(&view);
    let name = components
        .get("minecraft:item_model")
        .and_then(|v| v.as_str())
        .ok_or("no_model")?;
    let id = identifier(name).map_err(|_| "no_model")?;
    let definition = renderer.models.definitions.get(&id).ok_or("no_model")?;
    let ItemModelNode::Model(model) = &definition.model else {
        return Err("conditional_or_composite");
    };
    if !model.tints.is_empty() {
        return Err("tint");
    }
    Ok(layer.matrix)
}

fn static_model(
    renderer: &ItemRenderer,
    stack: &ItemStack,
    item: &ItemRenderState,
    bounds: Bounds,
) -> Option<Model> {
    if !bounds.0.is_finite() || !bounds.1.is_finite() {
        return None;
    }
    Some(Model {
        bounds,
        matrix: static_matrix(renderer, stack, item).ok()?,
        templates: Default::default(),
    })
}

// Project the actual model box after shelf placement. A fixed block box
// would hide oversized pack models. Keep a margin for matrix roundoff.
fn projected_bounds(pose: Mat4, (lo, hi): Bounds) -> Option<Bounds> {
    if !lo.is_finite() || !hi.is_finite() || !lo.cmple(hi).all() {
        return None;
    }
    let center = pose.transform_point3((lo + hi) * 0.5);
    let half = (hi - lo) * 0.5;
    let radius = pose.x_axis.truncate().abs() * half.x
        + pose.y_axis.truncate().abs() * half.y
        + pose.z_axis.truncate().abs() * half.z
        + Vec3::splat(1.0 / 256.0);
    let (min, max) = (center - radius, center + radius);
    (min.is_finite() && max.is_finite()).then_some((min, max))
}

fn outside(view: Option<&JoinedFrusta>, pose: Mat4, bounds: Bounds) -> bool {
    view.is_some_and(|v| {
        projected_bounds(pose, bounds).is_some_and(|(min, max)| !v.intersects(min, max))
    })
}

// transform_point3 adds the combined translation last. Subtracting the camera
// from already rounded vertices would make the template view-dependent.
fn bake(
    game: &Game<'_>,
    item: &mut ItemRenderState,
    pose: Mat4,
    matrix: Mat4,
    light: u32,
    out: &mut Vec<Vertex>,
) -> Vec<Vertex> {
    let vertices = local_vertices(game, item, pose);
    ShelfTemplate::replay(&vertices, (pose * matrix).w_axis.truncate(), light, out);
    vertices
}

fn local_vertices(game: &Game<'_>, item: &mut ItemRenderState, pose: Mat4) -> Vec<Vertex> {
    let mut linear = pose;
    linear.w_axis = Vec4::W;
    item.layers[0].matrix.w_axis = Vec4::W;
    let mut vertices = Vec::new();
    game.submit_item_world(item, linear, 0, &mut vertices);
    vertices
}

impl Game<'_> {
    // The cache can replay a missing packet from its template on either VP
    // path. The user-memory index table is only needed at submission.
    pub(super) fn dx9_defer_items(&self) -> bool {
        let Some(r) = self.renderer.as_ref() else {
            return false;
        };
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        if let Some((_, direct)) = r.dx9_trial_device() {
            return self.profile.dx9_plan(direct).defer;
        }
        r.is_d3d9()
    }

    pub(super) fn dx9_share_carts(&self) -> bool {
        let Some(r) = self.renderer.as_ref() else {
            return false;
        };
        #[cfg(feature = "legacy-d3d9-coverage-test")]
        if let Some((_, direct)) = r.dx9_trial_device() {
            return self.profile.dx9_plan(direct).carts;
        }
        r.is_d3d9()
    }
}

// Keep one quad for ordering in the opaque stream. Template and light are
// already in ShelfDraw. Save the exact original translation for a miss.
fn deferred_translation(
    enabled: bool,
    template: &ShelfTemplate,
    translation: Vec3,
) -> Option<Vec3> {
    (enabled && template.can_defer()).then_some(translation)
}

impl Cache {
    /// Frame models have six directions and four variants. Cache one copy
    /// per orientation, in local coordinates. Only stage a surviving draw.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn body(
        &mut self,
        key: usize,
        quads: usize,
        at: [i32; 3],
        position: Vec3,
        light: u32,
        emit: impl FnOnce(&mut Vec<Vertex>),
        out: &mut Vec<Vertex>,
    ) -> Option<ShelfDraw> {
        const LIMIT: usize = (1 << 20) / size_of::<Vertex>();
        let slot = self.bodies.get_mut(key)?;
        if slot.is_none() {
            if quads > (LIMIT - self.body_vertices) / 4 {
                return None;
            }
            let mut vertices = Vec::with_capacity(quads * 4);
            emit(&mut vertices);
            if vertices.len() != quads * 4 || vertices.is_empty() {
                return None;
            }
            self.body_vertices += vertices.len();
            *slot = Some(Arc::new(ShelfTemplate::frame_body(vertices, self.nether)));
        }
        let template = slot.as_ref()?;
        let draw = ShelfDraw {
            first: out.len(),
            deferred: deferred_translation(self.defer_bodies, template, position),
            at,
            offset: Vec3::splat(0.5),
            light,
            template: template.clone(),
        };
        draw.emit_source(position, out);
        Some(draw)
    }

    pub(super) fn begin(&mut self, game: &Game<'_>) {
        let renderer = &game.pack.item_renderer;
        let atlas = game.gui.atlas.revision;
        let nether = game.nether_lighting();
        if self.renderer.as_ptr() != Arc::as_ptr(renderer)
            || self.atlas != atlas
            || self.nether != nether
        {
            self.models.clear();
            self.frames = FrameTemplates::default();
            self.resolved = Default::default();
            self.bodies = Default::default();
            self.body_vertices = 0;
            self.vertices = 0;
            self.renderer = Arc::downgrade(renderer);
            self.atlas = atlas;
            self.nether = nether;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &mut self,
        game: &Game<'_>,
        stack: &ItemStack,
        yaw: f32,
        light: u32,
        at: [i32; 3],
        relative: Vec3,
        resolve: impl FnOnce() -> ItemRenderState,
        place: impl Fn(Bounds, Vec3) -> Mat4,
        out: &mut Vec<Vertex>,
    ) -> Result<bool, &'static str> {
        let view = game.view_frustum.as_ref();
        let renderer = &game.pack.item_renderer;
        let simple = plain_stack(renderer, stack);
        let facing = match yaw {
            0.0 => 0,
            -90.0 => 1,
            -180.0 => 2,
            -270.0 => 3,
            _ => 4,
        };
        if simple && let Some(Some(model)) = self.models.get(&stack.item) {
            let pose = place(model.bounds, relative);
            if outside(view, pose, model.bounds) {
                return Ok(false);
            }
            if let Some(template) = &model.templates[facing] {
                let translation = (pose * model.matrix).w_axis.truncate();
                if template.eligible {
                    let draw = ShelfDraw {
                        deferred: deferred_translation(self.defer, template, translation),
                        first: out.len(),
                        at,
                        offset: (place(model.bounds, Vec3::ZERO) * model.matrix)
                            .w_axis
                            .truncate(),
                        light,
                        template: template.clone(),
                    };
                    draw.emit_source(translation, out);
                    self.draws.push(draw);
                } else {
                    ShelfTemplate::replay(&template.vertices, translation, light, out);
                }
                return Ok(false);
            }
        }
        let mut item = resolve();
        if item.is_empty() {
            return Ok(false);
        }
        let bounds = item.bounding_box();
        let pose = place(bounds, relative);
        if simple && self.models.len() < MAX_MODELS && !self.models.contains_key(&stack.item) {
            self.models.insert(
                stack.item.clone(),
                static_model(renderer, stack, &item, bounds),
            );
        }
        // Special renderers can emit geometry beyond their reported extents.
        if item
            .layers
            .iter()
            .all(|l| matches!(l.geometry, LayerGeometry::Quads(_)))
            && outside(view, pose, bounds)
        {
            return Ok(false);
        }
        if simple
            && let Some(Some(model)) = self.models.get_mut(&stack.item)
            && let LayerGeometry::Quads(baked) = &item.layers[0].geometry
            && baked.quads.len() <= (MAX_VERTICES - self.vertices) / 4
        {
            let vertices = bake(game, &mut item, pose, model.matrix, light, out);
            self.vertices += vertices.len();
            model.templates[facing] = Some(Arc::new(ShelfTemplate::new(vertices)));
            return Err("cold");
        }
        let placement = Some((at, place(bounds, Vec3::ZERO).w_axis.truncate()));
        let hit = self.resolved.draw(
            game,
            &mut item,
            pose,
            light,
            out,
            placement,
            self.defer,
            ShelfTemplate::new,
        )?;
        if let Some(draw) = hit.draw {
            self.draws.push(draw);
        }
        Ok(true)
    }
}

// The old cache skips resolution only for context-independent models. The
// second cache runs *after* live resolution, so clocks, changed components,
// tints and model overrides all get to select their geometry every frame.
#[derive(Hash, PartialEq, Eq)]
struct ResolvedKey {
    model: usize,
    matrix: [u32; 16],
    orientation: [u32; 9],
    colors: [i32; 4],
    tier: u8,
}

impl ResolvedKey {
    fn new(model: usize, matrix: Mat4, pose: Mat4, tints: &[i32], tier: u8) -> Option<Self> {
        if tints.len() > 4 || !matrix.is_finite() || matrix.row(3) != Vec4::W {
            return None;
        }
        // submit_quads fills missing tint indices with opaque white.
        let mut colors = [-1; 4];
        colors[..tints.len()].copy_from_slice(tints);
        Some(Self {
            model,
            matrix: matrix.to_cols_array().map(f32::to_bits),
            orientation: orientation(pose),
            colors,
            tier,
        })
    }
}

struct ResolvedEntry {
    // Reserve the Arc allocation while its address is a key. This prevents
    // pointer reuse after eviction without keeping the mesh payload alive.
    _identity: Weak<BakedItemModel>,
    template: Arc<ShelfTemplate>,
}

#[derive(Default)]
struct ResolvedTemplates {
    entries: HashMap<ResolvedKey, ResolvedEntry>,
    vertices: usize,
}

pub(super) struct Reuse {
    pub(super) draw: Option<ShelfDraw>,
    pub(super) resolved: bool,
}

impl ResolvedTemplates {
    // Each display context has its own bounded pool. Do not evict the
    // existing static CPU templates when a selector cycles through models.
    fn lookup(
        &mut self,
        game: &Game<'_>,
        item: &mut ItemRenderState,
        pose: Mat4,
        make: fn(Vec<Vertex>) -> ShelfTemplate,
    ) -> Result<(Arc<ShelfTemplate>, bool), &'static str> {
        let [layer] = item.layers.as_slice() else {
            return Err("layers");
        };
        if item.animated || layer.foil != FoilType::None {
            return Err("animated_or_foil");
        }
        if item.hdr_light != 0 {
            return Err("hdr");
        }
        let LayerGeometry::Quads(baked) = &layer.geometry else {
            return Err("special");
        };
        let key = ResolvedKey::new(
            Arc::as_ptr(baked) as usize,
            layer.matrix,
            pose,
            &layer.tints,
            item.hdr_tier,
        )
        .ok_or("matrix_or_tints")?;
        if let Some(entry) = self.entries.get(&key) {
            return Ok((entry.template.clone(), true));
        }
        const LIMIT: usize = (2 << 20) / size_of::<Vertex>();
        if self.entries.len() >= 256 || baked.quads.len() > (LIMIT - self.vertices) / 4 {
            return Err("resolved_capacity");
        }
        let identity = Arc::downgrade(baked);
        let template = Arc::new(make(local_vertices(game, item, pose)));
        self.vertices += template.vertices.len();
        self.entries.insert(
            key,
            ResolvedEntry {
                _identity: identity,
                template: template.clone(),
            },
        );
        Ok((template, false))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        game: &Game<'_>,
        item: &mut ItemRenderState,
        pose: Mat4,
        light: u32,
        out: &mut Vec<Vertex>,
        placement: Option<([i32; 3], Vec3)>,
        defer: bool,
        make: fn(Vec<Vertex>) -> ShelfTemplate,
    ) -> Result<Reuse, &'static str> {
        let matrix = item
            .layers
            .first()
            .map(|l| l.matrix)
            .unwrap_or(Mat4::IDENTITY);
        let (template, hit) = match self.lookup(game, item, pose, make) {
            Ok(entry) => entry,
            Err(reason) => {
                game.submit_item_world(item, pose, light, out);
                return Err(reason);
            }
        };
        let translation = (pose * matrix).w_axis.truncate();
        if !hit {
            ShelfTemplate::replay(&template.vertices, translation, light, out);
            return Err("resolved_cold");
        }
        let draw = if let Some((at, origin)) = placement.filter(|_| template.eligible) {
            let draw = ShelfDraw {
                first: out.len(),
                deferred: deferred_translation(defer, &template, translation),
                at,
                offset: origin + pose.transform_vector3(matrix.w_axis.truncate()),
                light,
                template,
            };
            draw.emit_source(translation, out);
            Some(draw)
        } else {
            ShelfTemplate::replay(&template.vertices, translation, light, out);
            None
        };
        Ok(Reuse {
            draw,
            resolved: true,
        })
    }
}

// FIXED and ON_SHELF have different display transforms. Share the eligibility
// rules and vertex encoder, but never reuse one context's geometry in the other.
#[derive(Default)]
pub(super) struct FrameTemplates {
    pub(super) defer: bool,
    resolved: ResolvedTemplates,
    models: HashMap<Arc<str>, Option<Framed>>,
    vertices: usize,
}
struct Framed {
    matrix: Mat4,
    orientations: Vec<([u32; 9], Arc<ShelfTemplate>)>,
}

fn orientation(pose: Mat4) -> [u32; 9] {
    glam::Mat3::from_mat4(pose)
        .to_cols_array()
        .map(f32::to_bits)
}

impl FrameTemplates {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &mut self,
        game: &Game<'_>,
        stack: &ItemStack,
        pose: Mat4,
        light: u32,
        resolve: impl FnOnce() -> ItemRenderState,
        out: &mut Vec<Vertex>,
        placement: Option<([i32; 3], Vec3)>,
    ) -> Result<Reuse, &'static str> {
        let renderer = &game.pack.item_renderer;
        let simple = plain_stack(renderer, stack);
        let key = orientation(pose);
        if simple
            && let Some(Some(model)) = self.models.get(&stack.item)
            && let Some((_, template)) =
                model.orientations.iter().find(|(cached, _)| *cached == key)
        {
            let first = out.len();
            let translation = (pose * model.matrix).w_axis.truncate();
            let draw = placement
                .filter(|_| template.eligible)
                .map(|(at, origin)| ShelfDraw {
                    deferred: deferred_translation(self.defer, template, translation),
                    first,
                    at,
                    offset: origin + pose.transform_vector3(model.matrix.w_axis.truncate()),
                    light,
                    template: template.clone(),
                });
            if let Some(draw) = &draw {
                draw.emit_source(translation, out);
            } else {
                ShelfTemplate::replay(&template.vertices, translation, light, out);
            }
            return Ok(Reuse {
                draw,
                resolved: false,
            });
        }
        let mut item = resolve();
        if simple && self.models.len() < MAX_MODELS && !self.models.contains_key(&stack.item) {
            let entry = static_matrix(renderer, stack, &item)
                .ok()
                .map(|matrix| Framed {
                    matrix,
                    orientations: Vec::new(),
                });
            self.models.insert(stack.item.clone(), entry);
        }
        if simple
            && let Some(Some(model)) = self.models.get_mut(&stack.item)
            && model.orientations.len() < 48
            && let [layer] = item.layers.as_slice()
            && let LayerGeometry::Quads(baked) = &layer.geometry
            && baked.quads.len() <= (MAX_VERTICES - self.vertices) / 4
        {
            let vertices = bake(game, &mut item, pose, model.matrix, light, out);
            self.vertices += vertices.len();
            model
                .orientations
                .push((key, Arc::new(ShelfTemplate::framed_item(vertices))));
            return Err("cold");
        }
        self.resolved.draw(
            game,
            &mut item,
            pose,
            light,
            out,
            placement,
            self.defer,
            ShelfTemplate::framed_item,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved_identity_tracks_the_selected_asset_colors_and_transform() {
        let key = |id, matrix, pose, colors: &[i32], tier| {
            ResolvedKey::new(id, matrix, pose, colors, tier).unwrap()
        };
        let i = Mat4::IDENTITY;
        let a = key(1, i, i, &[0x11], 0);
        let moved = Mat4::from_translation(Vec3::X);
        assert!(a == key(1, i, moved, &[0x11], 0));
        assert!(a != key(2, i, i, &[0x11], 0));
        assert!(a != key(1, i, i, &[0x22], 0));
        assert!(a != key(1, moved, i, &[0x11], 0));
        assert!(a != key(1, i, Mat4::from_rotation_z(1.), &[0x11], 0));
        assert!(a != key(1, i, i, &[0x11], 1));
        assert!(ResolvedKey::new(1, i, i, &[0; 5], 0).is_none());
        assert!(ResolvedKey::new(1, Mat4::NAN, i, &[], 0).is_none());
    }

    #[test]
    fn shared_frame_body_keeps_live_position_and_light() {
        let mut cache = Cache::default();
        let mut out = Vec::new();
        let v = Vertex {
            pos: [-0.5, 0.5, 0.125],
            uv: [0.1, 0.4],
            layer: 0,
            color: u32::MAX,
            light: 0,
            normal: [0, 127, 0, -127],
            glint_uv: [0.; 2],
        };
        let a = cache
            .body(
                23,
                1,
                [0; 3],
                Vec3::ZERO,
                0x7030,
                |o| o.extend([v; 4]),
                &mut out,
            )
            .unwrap();
        let b = cache
            .body(
                23,
                1,
                [1, 0, 0],
                Vec3::X,
                0x5080,
                |_| panic!("rebuilt frame body"),
                &mut out,
            )
            .unwrap();
        assert!(Arc::ptr_eq(&a.template, &b.template));
        assert_eq!((out.len(), cache.body_vertices), (8, 4));
        assert_eq!((out[0].light, out[4].light), (0x7030, 0x5080));
        assert_eq!(out[4].pos, [0.5, 0.5, 0.125]);
        assert!(
            cache
                .body(
                    0,
                    usize::MAX,
                    [0; 3],
                    Vec3::ZERO,
                    0,
                    |_| unreachable!(),
                    &mut out
                )
                .is_none()
        );
        assert_eq!(out.len(), 8);
    }

    #[test]
    fn frame_orientation_ignores_translation_but_preserves_item_rotation_and_scale() {
        let pose = Mat4::from_rotation_y(1.2) * Mat4::from_rotation_x(0.7);
        for p in [Vec3::ZERO, Vec3::splat(40.), Vec3::new(-11.45, 3.2, 0.53)] {
            let moved = Mat4::from_translation(p) * pose;
            assert_eq!(orientation(pose), orientation(moved));
            assert_ne!(
                orientation(pose),
                orientation(moved * Mat4::from_rotation_z(0.785))
            );
            assert_ne!(
                orientation(pose),
                orientation(moved * Mat4::from_scale(Vec3::splat(0.5)))
            );
        }
    }

    #[test]
    fn projected_box_keeps_overhanging_corners_for_every_facing() {
        let (lo, hi) = (Vec3::new(-7., -2., -1.), Vec3::new(4., 3., 5.));
        for yaw in [0_f32, -90., -180., -270., 180.] {
            let pose = Mat4::from_translation(Vec3::new(51.5, -6.75, 4.))
                * Mat4::from_rotation_y(yaw.to_radians())
                * Mat4::from_scale(Vec3::splat(0.25));
            let (min, max) = projected_bounds(pose, (lo, hi)).unwrap();
            for x in [lo.x, hi.x] {
                for y in [lo.y, hi.y] {
                    for z in [lo.z, hi.z] {
                        let p = pose.transform_point3(Vec3::new(x, y, z));
                        assert!(min.cmple(p).all() && p.cmple(max).all());
                    }
                }
            }
        }
        assert!(projected_bounds(Mat4::IDENTITY, (Vec3::NAN, hi)).is_none());
        assert!(projected_bounds(Mat4::IDENTITY, (hi, lo)).is_none());
    }

    #[test]
    fn translated_templates_match_full_transform_and_keep_emission() {
        let layer = Mat4::from_translation(Vec3::new(0.17, -0.53, 0.94))
            * Mat4::from_rotation_z(0.74)
            * Mat4::from_scale(Vec3::new(1.2, 0.55, 0.24));
        let p = Vec3::new(-1.125, 0.112, 1.375);
        for yaw in [0_f32, -90., -180., -270., 180.] {
            let linear =
                Mat4::from_rotation_y(yaw.to_radians()) * Mat4::from_scale(Vec3::splat(0.25));
            let mut local = layer;
            local.w_axis = Vec4::W;
            let v = Vertex {
                pos: (linear * local).transform_point3(p).to_array(),
                uv: [0.5, 0.1],
                layer: 2,
                color: 0xffabcdef,
                light: 0x7000,
                normal: [0, 0, 0, 127],
                glint_uv: [0., 0.],
            };
            for z in [-62.3, -0.02, 0.1, 59.7] {
                let full = Mat4::from_translation(Vec3::new(-0.31, 3.17, z)) * linear * layer;
                let mut out = Vec::new();
                for light in [0x3040, 0xe030] {
                    ShelfTemplate::replay(&[v], full.w_axis.truncate(), light, &mut out);
                }
                assert_eq!(out[0].pos, full.transform_point3(p).to_array());
                assert_eq!((out[0].light, out[1].light), (0x7040, 0xe030));
                assert_eq!(
                    (out[0].color, out[1].uv, out[1].layer),
                    (v.color, v.uv, v.layer)
                );
            }
        }
    }
}
