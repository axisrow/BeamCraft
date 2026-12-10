// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Original display-only perspective and orthographic projection (V13) and Lambert lighting;
// no engineering computation.
struct Camera { right: vec4f, up: vec4f, back: vec4f, eye: vec4f, params: vec4f, mode: vec4f, tint: vec4f }
@group(0) @binding(0) var<uniform> camera: Camera;
// The V15 cut plane: a count and up to 16 half-spaces (normal.xyz, -normal·point). A fragment
// outside any half-space is discarded, so the model is cut in the image only and never in data.
// The last `soft` planes are a view's depth slab drawn faintly beyond, not cut away.
struct Clip { count: u32, soft: u32, pad1: u32, pad2: u32, planes: array<vec4f, 16> }
@group(0) @binding(1) var<uniform> clip: Clip;
// The V17 colour overlay: a per-instance tint (rgb colour, a = 1 - transparency). White keeps
// the pipeline's own colours, so an element no rule matches draws exactly as before.
struct Out { @builtin(position) position: vec4f, @location(0) normal: vec3f, @location(1) world: vec3f, @location(2) tint: vec4f, @location(3) cap: f32 }
fn rotate(v: vec3f, q: vec4f) -> vec3f {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}
fn project_world(world: vec3f) -> vec4f {
    let v = world - camera.eye.xyz;
    let d = -dot(v, camera.back.xyz);
    let near = camera.params.z;
    let far = camera.params.w;
    let screen = vec2f(
        dot(v, camera.right.xyz) / (camera.params.x * camera.params.y),
        dot(v, camera.up.xyz) / camera.params.x,
    );
    let linear_depth = (d - near) / (far - near);
    // Interpolating between perspective and orthographic clip depths can round away the
    // orthographic depth on backends that lower mix to a subtract and add at weight one.
    if (camera.mode.x == 1.0) {
        return vec4f(screen, linear_depth, 1.0);
    }
    return vec4f(screen, far * linear_depth, d);
}

struct EdgeOut {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(perspective, sample) world: vec3f,
    @location(1) @interpolate(flat) face_a: vec3f,
    @location(2) @interpolate(flat) face_b: vec3f,
    @location(3) @interpolate(flat) concave: f32,
}
// Use a narrow triangle strip for a seam. In a tightly zoomed orthographic view the hardware
// line rasterizer can give it a different fragment depth from the two faces it borders.
@vertex fn intersection_vertex(
    @location(0) start: vec3f,
    @location(1) end: vec3f,
    @location(2) face_a: vec3f,
    @location(3) face_b: vec3f,
    @builtin(vertex_index) vertex: u32,
) -> EdgeOut {
    let clipped = EdgeOut(vec4f(0.0, 0.0, -1.0, 1.0), start, face_a, face_b, 1.0);
    var a = start;
    var b = end;
    let da = -dot(a - camera.eye.xyz, camera.back.xyz) - camera.params.z;
    let db = -dot(b - camera.eye.xyz, camera.back.xyz) - camera.params.z;
    if (da < 0.0 && db < 0.0) {
        return clipped;
    }
    if (da < 0.0) { a = mix(a, b, da / (da - db)); }
    if (db < 0.0) { b = mix(b, a, db / (db - da)); }
    let pa = project_world(a);
    let pb = project_world(b);
    let screen = vec2f(camera.params.y, 1.0);
    let delta = (pb.xy / pb.w - pa.xy / pa.w) * screen;
    let squared = dot(delta, delta);
    if (squared < 1e-16) {
        return clipped;
    }
    let along = delta * inverseSqrt(squared);
    let across = vec2f(-along.y, along.x);
    let at_end = vertex >= 2u;
    let sign = select(-1.0, 1.0, (vertex & 1u) == 1u);
    var position = select(pa, pb, at_end);
    let pixel = camera.mode.y / screen;
    let offset = (sign * across + select(-along, along, at_end) * 0.5) * 1.4 * pixel;
    position = vec4f(position.xy + offset * position.w, position.zw);
    return EdgeOut(position, select(a, b, at_end), face_a, face_b, 1.0);
}
@vertex fn body_edge(
    @location(0) p: vec3f,
    @location(2) t: vec3f,
    @location(3) q: vec4f,
    @location(7) face_a: vec3f,
    @location(8) face_b: vec3f,
    @location(9) concave: f32,
) -> EdgeOut {
    let world = rotate(p, q) + t;
    return EdgeOut(project_world(world), world, rotate(face_a, q), rotate(face_b, q), concave);
}
fn model_edge_visible(world: vec3f) -> bool {
    if (camera.tint.a <= 0.0) { return false; }
    for (var i = 0u; i < clip.count; i += 1u) {
        let plane = clip.planes[i];
        if (dot(plane.xyz, world) + plane.w < 0.0) { return false; }
    }
    return true;
}
struct EdgeFragment { @location(0) colour: vec4f, @builtin(frag_depth) depth: f32 }

fn pixel_ray(position: vec4f) -> vec3f {
    let ndc = vec2f(2.0 * position.x * camera.mode.w - 1.0, 1.0 - 2.0 * position.y * camera.mode.y);
    let uv = ndc * camera.params.x * vec2f(camera.params.y, 1.0);
    return uv.x * camera.right.xyz + uv.y * camera.up.xyz;
}

fn edge_fragment(o: EdgeOut, seam: bool, colour: vec4f) -> EdgeFragment {
    if (!model_edge_visible(o.world)) { discard; }
    let projected = project_world(o.world);
    let pixel = pixel_ray(o.position);
    let direction = -camera.back.xyz + (1.0 - camera.mode.x) * pixel;
    let incidence = vec2f(dot(o.face_a, direction), dot(o.face_b, direction));
    if (camera.mode.z == 0.0) {
        if (seam && max(incidence.x, incidence.y) > 1e-5) { discard; }
        if (!seam && clip.count == 0u && min(incidence.x, incidence.y) > 1e-5) { discard; }
    }
    let relative = o.world - camera.eye.xyz;
    let on_ray = pixel * projected.w;
    let lateral = (dot(on_ray, camera.right.xyz) - dot(relative, camera.right.xyz)) * camera.right.xyz
        + (dot(on_ray, camera.up.xyz) - dot(relative, camera.up.xyz)) * camera.up.xyz;
    // The stroke covers an area. Compare each sample with the depth of the faces at that
    // sample. A convex edge encloses material behind both faces. A concave edge or seam
    // encloses it behind either face. An edge-on face cannot supply a reliable depth.
    let a = incidence.x < -0.01;
    let b = incidence.y < -0.01;
    let da = -dot(o.face_a, lateral) / min(incidence.x, -0.01);
    let db = -dot(o.face_b, lateral) / min(incidence.y, -0.01);
    var offset = select(0.0, db, b);
    if (a) {
        offset = select(da, select(max(da, db), min(da, db), o.concave > 0.5), b);
    }
    // Apply the view-depth delta directly; reprojecting a small world displacement loses
    // precision when an assembly is far from the scene origin.
    let near = camera.params.z;
    let far = camera.params.w;
    let range = far - near;
    let base_depth = projected.z / projected.w;
    var depth = base_depth + offset / range;
    if (camera.mode.x == 0.0) {
        let d = projected.w;
        depth = base_depth + far * near / range * offset / (d * max(near, d + offset));
    }
    return EdgeFragment(colour, clamp(depth - 2.4e-7, 0.0, 1.0));
}
@fragment fn intersection_colour(o: EdgeOut) -> EdgeFragment {
    return edge_fragment(o, true, vec4f(0.08, 0.12, 0.15, 1.0));
}
@fragment fn body_edge_colour(o: EdgeOut) -> EdgeFragment {
    return edge_fragment(o, false, vec4f(0.133, 0.169, 0.196, 1.0));
}

struct GuideOut { @builtin(position) position: vec4f, @location(0) colour: vec4f }
@vertex fn guide_vertex(@location(0) world: vec3f, @location(1) colour: vec4f) -> GuideOut {
    return GuideOut(project_world(world), colour);
}
@fragment fn guide_colour(o: GuideOut) -> @location(0) vec4f { return o.colour; }

@vertex fn instanced(
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) t: vec3f,
    @location(3) q: vec4f,
    @location(4) tint: vec4f,
    @location(5) bmin: vec3f,
    @location(6) bmax: vec3f,
) -> Out {
    var world = rotate(p, q) + t;
    // The face-on cap (issue 584 item 4): beyond a cut plane a body shows nothing when the eye
    // looks straight along that plane's normal — its walls are edge-on and rasterize no
    // fragments, so the crossing outline never fires, and a depth slab clips both end faces
    // and drops the body entirely. A plane the view runs along takes the body's far geometry
    // onto itself; the fragment paints that clamped face as the section. Oblique views keep
    // the opened-inside presentation (issue 569 item 1). Plane normals arrive normalized.
    // Only a body the plane cuts through may take the cap: the instance's bounds box straddles
    // the plane. A body lying entirely beyond stays invisible, and one entirely on the kept
    // side has no vertex beyond, so the box test alone keeps both as they were.
    var cap = 0.0;
    for (var i = 0u; i < clip.count; i += 1u) {
        let plane = clip.planes[i];
        if (abs(dot(camera.back.xyz, plane.xyz)) > 0.99) {
            // The box's distance interval, from the per-component extremes: dotting the two
            // corners is the exact interval only when every normal component shares a sign, and
            // a mixed-sign normal can put both corners on one side of a plane the box truly
            // straddles, which would silently drop a cut body's cap (review of issue 584 item 4).
            let positive = max(plane.xyz, vec3f(0.0));
            let negative = min(plane.xyz, vec3f(0.0));
            let low = dot(positive, bmin) + dot(negative, bmax) + plane.w;
            let high = dot(positive, bmax) + dot(negative, bmin) + plane.w;
            if ((low < 0.0) != (high < 0.0)) {
                let d = dot(plane.xyz, world) + plane.w;
                if (d < 0.0) {
                    world = world - d * plane.xyz;
                    cap = 1.0;
                }
            }
        }
    }
    var o: Out;
    // Perspective keeps the view depth as w so the GPU divides, and its z term is clip space
    // (NDC after that divide). Orthographic puts the lateral scale in params.xy (half-height,
    // aspect), sets w to 1, and maps the depth linearly into NDC itself.
    o.position = project_world(world);
    o.normal = rotate(n, q);
    o.world = world;
    o.tint = tint;
    o.cap = cap;
    return o;
}
// Discards every fragment outside all half-spaces: the cut is a display filter. The verdict
// also marks the surface's crossing of a plane — one pixel wide in screen space — so the
// fragment can draw the section outline there, carries the vertex stage's clamped-face mark,
// and reports whether a cut is applied at all, so the shader can take over back-face culling
// while one is (issue 569 item 1).
struct CutVerdict { kept: bool, edge: bool, cap: f32 }
const CUT_OUTLINE: vec3f = vec3f(0.0, 0.7059, 0.8471); // the app's overlay ink (BRAND)
fn cut_verdict(world: vec3f, cap: f32) -> CutVerdict {
    var verdict = CutVerdict(true, false, cap);
    // Derivatives stay in uniform control flow: the plane count is a uniform.
    for (var i = 0u; i < clip.count; i += 1u) {
        let plane = clip.planes[i];
        let d = dot(plane.xyz, world) + plane.w;
        if (d < 0.0) { verdict.kept = false; }
        if (abs(d) < fwidth(d)) { verdict.edge = true; }
    }
    return verdict;
}
// The faint pass of a view that shows the parts beyond its depth (`soft` planes): only what
// the hard cut keeps and the slab leaves out is drawn, lightly, over the opaque pass, without
// writing depth, so the part inside the slab stays in full and the rest of it stays visible.
@fragment fn shade_beyond(o: Out, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let hard = clip.count - clip.soft;
    var inside = true;
    for (var i = 0u; i < clip.count; i += 1u) {
        let plane = clip.planes[i];
        let d = dot(plane.xyz, o.world) + plane.w;
        if (d < 0.0) {
            if (i < hard) { discard; }
            inside = false;
        }
    }
    if (inside || !front) { discard; }
    // A back face is only seen where a cut opened the body: it is lit as the side it shows.
    let n = select(-1.0, 1.0, front) * normalize(o.normal);
    let base = view_colour(mix(vec3f(0.38, 0.51, 0.59), vec3f(0.74, 0.80, 0.84), clamp(n.z, 0.0, 1.0)));
    let light = 0.55 + 0.45 * max(dot(n, normalize(vec3f(0.3, -0.4, 0.85))), 0.0);
    return vec4f(overlay(base, o.tint.rgb, n) * light, 0.22);
}
// The model view tint (V12): a fully transparent view draws nothing, and a colour override
// replaces the base colour of the model faces; a negative red keeps the pipeline colour.
fn view_colour(base: vec3f) -> vec3f {
    if (camera.tint.a <= 0.0) { discard; }
    return select(base, camera.tint.rgb, camera.tint.r >= 0.0);
}
// The overlay colour of a face: a white tint keeps the model colour exactly; any other tint
// replaces it (as a colour override reads in Revit or Tekla), keeping a little of the face's
// up-facing shading so the shape still reads.
fn overlay(base: vec3f, tint: vec3f, n: vec3f) -> vec3f {
    if (all(tint >= vec3f(0.999))) { return base; }
    return tint * mix(0.82, 1.0, clamp(n.z, 0.0, 1.0));
}
// The body colour of a fragment under a cut: the section ink on the clamped cap face and at
// the plane crossing, the dimmed inside on a back face (the cut opened the body there),
// otherwise the lit face. The cap lies on the plane, so its crossing test would be float
// noise: the vertex mark decides, not the derivative edge. With no cut the pipeline's own
// back-face cull applies, so this never sees a back face — it is copied into the shader so a
// cut can lift the cull without a second pipeline set.
fn cut_shade(front: bool, verdict: CutVerdict, lit: vec3f, alpha: f32) -> vec4f {
    if (!verdict.kept || (!front && clip.count == 0u)) { discard; }
    if (verdict.cap > 0.5) { return vec4f(CUT_OUTLINE, alpha); }
    if (verdict.edge) { return vec4f(CUT_OUTLINE, alpha); }
    return vec4f(select(lit, lit * 0.8, !front), alpha);
}
// Cool steel faces keep the engineering model distinct from the application chrome. The
// overlay tint replaces the base colour (also in wireframe, which shares this fragment); a
// white tint leaves the face untouched.
@fragment fn shade(o: Out, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let verdict = cut_verdict(o.world, o.cap);
    // A back face is only seen where a cut opened the body: it is lit as the side it shows.
    let n = select(-1.0, 1.0, front) * normalize(o.normal);
    let base = view_colour(mix(vec3f(0.38, 0.51, 0.59), vec3f(0.74, 0.80, 0.84), clamp(n.z, 0.0, 1.0)));
    let light = 0.55 + 0.45 * max(dot(n, normalize(vec3f(0.3, -0.4, 0.85))), 0.0);
    return cut_shade(front, verdict, overlay(base, o.tint.rgb, n) * light, 1.0);
}
// The ghost preview of the member being placed: the same lighting on a distinct amber, so the
// not-yet-committed shape never reads as a model element.
@fragment fn shade_ghost(o: Out, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let verdict = cut_verdict(o.world, o.cap);
    // A back face is only seen where a cut opened the body: it is lit as the side it shows.
    let n = select(-1.0, 1.0, front) * normalize(o.normal);
    let light = 0.55 + 0.45 * max(dot(n, normalize(vec3f(0.3, -0.4, 0.85))), 0.0);
    return cut_shade(front, verdict, vec3f(0.85, 0.55, 0.1) * light, 1.0);
}
// The grey mode: the same lighting on one neutral grey, without the part colours.
@fragment fn shade_grey(o: Out, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let verdict = cut_verdict(o.world, o.cap);
    // A back face is only seen where a cut opened the body: it is lit as the side it shows.
    let n = select(-1.0, 1.0, front) * normalize(o.normal);
    let light = 0.55 + 0.45 * max(dot(n, normalize(vec3f(0.3, -0.4, 0.85))), 0.0);
    return cut_shade(front, verdict, view_colour(vec3f(0.62, 0.62, 0.62)) * light, 1.0);
}
// The transparent mode: the shaded colours at partial opacity; the pipeline blends and keeps
// depth testing but not depth writing, so hidden faces show through. The overlay tint carries
// its own transparency on top of the mode's base opacity.
@fragment fn shade_transparent(o: Out, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let verdict = cut_verdict(o.world, o.cap);
    // A back face is only seen where a cut opened the body: it is lit as the side it shows.
    let n = select(-1.0, 1.0, front) * normalize(o.normal);
    let base = view_colour(mix(vec3f(0.47, 0.71, 0.77), vec3f(0.96, 0.94, 0.88), clamp(n.z, 0.0, 1.0)));
    let light = 0.55 + 0.45 * max(dot(n, normalize(vec3f(0.3, -0.4, 0.85))), 0.0);
    return cut_shade(front, verdict, overlay(base, o.tint.rgb, n) * light, 0.45 * o.tint.a * camera.tint.a);
}
