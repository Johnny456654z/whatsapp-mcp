// A river running down through a landscape. Both are different every time: the
// path comes from `way` and `bend`, the look from `Land` in water.rs, and every
// detail from the seed in `bend`.
//
// The water is simulated (shallow water equations): it pours in at the top,
// runs downhill, and piles up, splashes and swirls where it meets the stone and
// the round button. `land` paints the landscape once, `push` moves the water by
// its own weight and `level` lets its height follow. `step` carries a picture of the dye along with it, and `fs`
// draws the result. Lengths are in points and times in seconds; the depth of
// the resting river is 1.

struct Splash {
    // position, age, size of the ink blot
    at: vec4f,
    // colour, and 1 if this slot is in use
    ink: vec4f,
}
struct Params {
    // width, height, time, calm (0 lively, 1 quiet behind text)
    view: vec4f,
    // colour running in, and 1 to start over with a still river
    base: vec4f,
    // step length, how much the round button stands in the water, how far down
    // the colour running in has come, 1 to start with a nearly dry bed
    misc: vec4f,
    // colour that is running out, and how far the picture has faded in
    old: vec4f,
    // direction the river runs in, half its width, how far it swings
    way: vec4f,
    // how tightly it bends, where the bends begin, seed, number of boulders
    bend: vec4f,
    // Colours of the land, each with one more number about it:
    // sand, and how much of a beach there is
    sand: vec4f,
    // open ground, and the size of the hills
    turf: vec4f,
    // rock, and the height of the hills
    rock: vec4f,
    // what lies on the heights, and from what height on
    high: vec4f,
    // plants, and how many there are
    leaf: vec4f,
    // their lighter kind, and the size of them all
    tips: vec4f,
    // what glows in the cracks, and how much of it
    glow: vec4f,
    // where the sun is, and how much the slopes are cut into steps
    sun: vec4f,
    // its light, and how ragged the shore is
    warm: vec4f,
    // how sharp the ridges are, how layered the rock is, how spiky the plants
    // are, how much the ground is broken into columns
    form: vec4f,
    // direction the hills lie in, how drawn out they are, size of the boulders
    lie: vec4f,
    splashes: array<Splash, 32>,
}
@group(0) @binding(0) var<uniform> u: Params;
@group(0) @binding(1) var dye: texture_2d<f32>;
@group(0) @binding(2) var smooth_: sampler;
// Depth, speed through the right and the lower side of the cell, foam.
@group(0) @binding(3) var flow: texture_2d<f32>;
// The landscape, and the distance to the waterline: negative on land.
@group(0) @binding(4) var ground: texture_2d<f32>;

// Radius of the button where the water meets it.
const ROCK = 79.0;
// Size of a cell of the simulation.
const CELL = 2.0;
// Usual speed of the river, its pull downhill, its drag, and its weight, which
// sets how fast waves run on it.
const SPEED = 118.0;
const DRAG = 0.0060;
const PULL = DRAG * SPEED * SPEED;
const WEIGHT = 9500.0;
// How steeply the eye looks down: across the screen and into the water.
const EYE = vec3f(0.0, 0.707, 0.707);

struct Out {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    // One triangle that covers the whole viewport.
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Out(vec4f(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0), p);
}

// In whole numbers: rounding would give neighbours different answers now and
// then, and cut the land in two.
fn hash2(p: vec2f) -> vec2f {
    var v = bitcast<vec2u>(vec2i(floor(p * 16.0))) * 1664525u + 1013904223u;
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2u(16u);
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2u(16u);
    return vec2f(v >> vec2u(8u)) / 16777216.0;
}

fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    let a = mix(hash2(i).x, hash2(i + vec2f(1.0, 0.0)).x, s.x);
    let b = mix(hash2(i + vec2f(0.0, 1.0)).x, hash2(i + vec2f(1.0, 1.0)).x, s.x);
    return mix(a, b, s.y);
}

// How far a point is down the river, and to its side, from the button.
fn along(p: vec2f) -> vec2f {
    let r = p - u.view.xy * 0.5;
    return vec2f(dot(r, u.way.xy), dot(r, vec2f(-u.way.y, u.way.x)));
}

// Half the river's width, and how far its middle swings to the side, by the
// distance downstream from the button. It widens to pass the button.
// `course` in water.rs must match.
fn course(a: f32) -> vec2f {
    let near = exp(-a * a / 19600.0);
    return vec2f(u.way.z + (126.0 - u.way.z) * near, u.way.w * sin(a * u.bend.x + u.bend.y) * (1.0 - near));
}

// ---------- the landscape ----------

// A different corner of the noise for every seed, turned so that its grid does
// not line up with the pixels.
fn place(p: vec2f) -> vec2f {
    return vec2f(0.8 * p.x - 0.6 * p.y, 0.6 * p.x + 0.8 * p.y) + vec2f(u.bend.z * 7.31, u.bend.z * 3.77);
}

// Boulder `k` in the stream: middle and radius.
fn boulder(k: i32) -> vec3f {
    let h = hash2(vec2f(u.bend.z + 0.5, f32(k) * 5.3 + 1.7));
    let g = hash2(vec2f(f32(k) * 3.1 + 9.2, u.bend.z + 2.5));
    let a = mix(118.0, 205.0, h.x) * select(1.0, -1.0, k % 2 == 0);
    let c = course(a);
    let b = c.y + (h.y - 0.5) * 1.1 * c.x;
    return vec3f(u.view.xy * 0.5 + u.way.xy * a + vec2f(-u.way.y, u.way.x) * b, mix(7.0, 16.0, g.x) * u.lie.w);
}

// Distance to the waterline, and to the nearest boulder's edge.
fn shore(p: vec2f) -> vec2f {
    let r = along(p);
    let c = course(r.x);
    let q = place(p / 44.0);
    let ragged = u.warm.w * (50.0 * (noise(q) - 0.5) + 14.0 * (noise(q * 2.9) - 0.5) + 4.0 * (noise(q * 8.0) - 0.5));
    let bank = c.x + ragged - abs(r.y - c.y);
    var stone = 1e3;
    for (var k = 0; k < i32(u.bend.w + 0.5); k++) {
        let b = boulder(k);
        let d = p - b.xy;
        stone = min(stone, length(d) - b.z * (0.75 + 0.5 * noise(place(d / 7.0) + f32(k) * 9.0)));
    }
    return vec2f(bank, stone);
}

// Ridges and valleys: finer ridges grow only on the bigger ones.
fn hills(p: vec2f) -> f32 {
    let across = dot(p, vec2f(-u.lie.y, u.lie.x));
    var q = place((dot(p, u.lie.xy) * u.lie.z * u.lie.xy + across * vec2f(-u.lie.y, u.lie.x)) / u.turf.w);
    q += 0.5 * vec2f(noise(q * 1.7 + 9.0), noise(q * 1.7 + 31.0));
    var amp = 0.62;
    var sum = 0.0;
    var on = 1.0;
    for (var i = 0; i < 7; i++) {
        let n = noise(q);
        let ridge = 1.0 - abs(2.0 * n - 1.0);
        sum += amp * mix(n * n * 1.3, ridge * ridge, u.form.x) * on;
        on = clamp(ridge * 1.5, 0.0, 1.0);
        amp *= 0.54;
        q = vec2f(1.62 * q.x + 1.18 * q.y, -1.18 * q.x + 1.62 * q.y) + 3.7;
    }
    return sum;
}

// Loose stones: height of the nearest one and a number of its own.
fn stones(p: vec2f, size: f32) -> vec2f {
    let q = place(p / size);
    let i = floor(q);
    var best = vec2f(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let g = i + vec2f(f32(x), f32(y));
            let h = hash2(g);
            let d = (q - g - 0.2 - 0.6 * h) * mix(vec2f(1.0, 1.35), vec2f(1.35, 1.0), h.y);
            let up = 1.0 - dot(d, d) / (0.16 + 0.14 * h.x);
            if up > best.x { best = vec2f(up, h.y); }
        }
    }
    return vec2f(sqrt(best.x) * size * 0.34, best.y);
}

// Broken ground: height of the column here, 0 to 1.
fn columns(p: vec2f) -> f32 {
    let q = place(p / 13.0);
    let i = floor(q);
    var near = 9.0;
    var up = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let g = i + vec2f(f32(x), f32(y));
            let h = hash2(g);
            let d = q - g - 0.15 - 0.7 * h;
            let far = dot(d, d);
            // Each one leans a little its own way.
            if far < near { near = far; up = fract(h.x * 7.0 + h.y * 3.0) + dot(d, h - 0.5) * 0.5; }
        }
    }
    return up;
}

// Slopes cut into steps.
fn stepped(h: f32) -> f32 {
    if u.sun.w <= 0.0 { return h; }
    let x = h / 11.0;
    return mix(h, (floor(x) + smoothstep(0.55, 0.95, fract(x))) * 11.0, u.sun.w);
}

// Height of the land in points; the water stands at 0.
fn relief(p: vec2f) -> f32 {
    let s = shore(p);
    let d = -min(s.x, s.y);
    if d < 0.0 { return stones(p, 7.0).x * 0.8 - 2.0; }
    if -s.x < 0.0 {
        // A boulder: a rough dome.
        return 13.0 * (1.0 - exp(-d / 4.5)) + 5.0 * noise(place(p / 5.0)) + 2.0 * noise(place(p / 2.2));
    }
    let away = smoothstep(4.0, 70.0, d);
    let beach = stones(p, 9.0).x * smoothstep(12.0 + 26.0 * u.sand.w, 6.0, d) * step_up(noise(place(p / 17.0)), 0.42);
    var up = stepped(hills(p) * mix(9.0, u.rock.w, away) + 16.0 * away);
    if u.form.w > 0.0 { up += columns(p) * 20.0 * u.form.w * smoothstep(8.0, 40.0, d); }
    return 6.0 * (1.0 - exp(-d / 5.0)) + up + beach + 1.6 * noise(place(p / 3.1));
}

fn step_up(x: f32, from_: f32) -> f32 {
    return smoothstep(from_, from_ + 0.18, x);
}

// Crown of the nearest tree: how high up in it, and a number of its own.
fn tree(p: vec2f) -> vec2f {
    let wide = 7.5 * u.tips.w;
    let q = p / wide;
    let i = floor(q);
    var best = vec2f(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let g = i + vec2f(f32(x), f32(y));
            let h = hash2(place(g));
            let at = (g + h) * wide;
            let d = p - at;
            // Too far off for even the widest crown.
            if dot(d, d) > 1.07 * wide * wide { continue; }
            // Trees grow in groves, away from the water.
            let grove = noise(place(at / 34.0) + 20.0) + 0.25 * h.y;
            if grove < mix(1.1, 0.60, u.leaf.w) { continue; }
            let s = shore(at);
            if s.x > -6.0 - 7.0 * u.tips.w || s.y < 6.0 { continue; }
            let fir = u.form.z;
            let jag = 1.0 + 0.30 * (noise(place(p / 1.3)) - 0.5) + fir * 0.20 * sin(atan2(d.y, d.x) * 9.0 + h.x * 40.0);
            let up = 1.0 - length(d) * jag / (u.tips.w * mix(2.6, 5.8, h.x * h.x) * (1.0 - 0.12 * fir));
            if up > best.x { best = vec2f(up, h.y); }
        }
    }
    return best;
}

@fragment
fn land(in: Out) -> @location(0) vec4f {
    let SUN = u.sun.xyz;
    let p = in.uv * u.view.xy;
    let s = shore(p);
    let bank = min(s.x, s.y);
    let h = relief(p);
    let e = 0.7;
    let g = vec2f(relief(p + vec2f(e, 0.0)) - h, relief(p + vec2f(0.0, e)) - h) / e;
    let n = normalize(vec3f(-g, 1.0));

    // Shadows of the hills, and hollows that see less sky.
    var sun = 1.0;
    for (var i = 1; i < 18; i++) {
        let l = f32(i) * 2.6;
        let gap = h + l * SUN.z / length(SUN.xy) * 0.8 - relief(p + SUN.xy / length(SUN.xy) * l);
        sun = min(sun, 0.5 + gap / (0.22 * l + 1.5));
    }
    sun = clamp(sun, 0.0, 1.0);
    var open = 0.0;
    for (var i = 0; i < 8; i++) {
        let a = f32(i) * 0.7854;
        open += clamp((relief(p + 7.0 * vec2f(cos(a), sin(a))) - h) / 14.0, 0.0, 1.0) / 8.0;
    }

    let sand = u.sand.rgb;
    let rock = u.rock.rgb;

    let patchy = noise(place(p / 13.0) + 5.0);
    let grain = noise(place(p / 1.4));
    let steep = length(g);
    var c: vec3f;
    if bank > 0.0 {
        // The bed of the river: pebbles.
        let peb = stones(p, 7.0);
        c = mix(sand * 0.45, mix(rock, sand, peb.y) * (0.7 + 0.6 * peb.y), smoothstep(0.0, 0.9, peb.x));
    } else if s.x > 0.0 {
        c = rock * (0.75 + 0.5 * patchy);
    } else {
        let d = -bank;
        c = mix(u.turf.rgb * (0.70 + 0.65 * patchy), rock * (0.80 + 0.4 * patchy), smoothstep(0.62, 1.25, steep + 0.35 * (patchy - 0.5)));
        c = mix(c, u.high.rgb, smoothstep(u.high.w, u.high.w + 24.0, h + 16.0 * (patchy - 0.5)) * smoothstep(1.7, 0.7, steep));
        // Layers in the walls.
        c *= 1.0 + u.form.y * (0.36 * noise(vec2f(h * 0.42 + 2.0 * noise(place(p / 30.0)), 1.0)) - 0.18);
        // Old snow and moss stay out of the shore's stones and sand.
        let peb = stones(p, 9.0);
        let beach = mix(sand * (0.75 + 0.4 * patchy), rock * (0.8 + 0.7 * peb.y), smoothstep(0.2, 1.4, peb.x));
        c = mix(beach, c, smoothstep(3.0, 6.0 + 20.0 * u.sand.w, d + 9.0 * (patchy - 0.5)));
        // Embers deep in the cracks.
        if u.glow.w > 0.0 {
            let crack = abs(noise(place(p / 21.0) + 3.0) - 0.5) + 0.35 * abs(noise(place(p / 7.0)) - 0.5);
            c += u.glow.w * u.glow.rgb * (smoothstep(0.035, 0.0, crack) + 0.22 * smoothstep(0.13, 0.0, crack)) * smoothstep(18.0, 40.0, d);
        }
    }
    c *= 0.86 + 0.28 * grain;
    let direct = max(dot(n, SUN), 0.0) * sun;
    var lit = c * (u.warm.rgb * direct + vec3f(0.36, 0.41, 0.48) * (1.0 - 0.75 * open));

    if u.leaf.w > 0.0 && s.x < -4.0 {
        // Shade first, then the crowns.
        let shade = max(tree(p + SUN.xy * 5.0 * u.tips.w).x, tree(p + SUN.xy * 2.5 * u.tips.w).x);
        lit *= 1.0 - 0.60 * smoothstep(0.0, 0.25, shade);
        let t = tree(p);
        if t.x > 0.0 {
            let slope = vec2f(tree(p + vec2f(0.6, 0.0)).x - t.x, tree(p + vec2f(0.0, 0.6)).x - t.x) / 0.6;
            let side = clamp(0.55 + dot(slope, -SUN.xy) * -1.7 * u.tips.w, 0.22, 1.15);
            var leaf = mix(u.leaf.rgb, u.tips.rgb, t.y * t.y);
            // Where there is snow it lies on the plants too.
            let snow = smoothstep(45.0, 18.0, u.high.w) * smoothstep(0.35, 1.0, noise(place(p / 1.6) + 4.0) + 0.45 * t.y);
            leaf = mix(leaf, u.high.rgb * 0.62, 0.75 * snow);
            lit = mix(lit, leaf * (0.35 + 1.25 * side) * (0.75 + 0.5 * grain) * (0.55 + 0.45 * sun), smoothstep(0.0, 0.12, t.x));
        }
    }
    return vec4f(lit, bank);
}

fn scene(p: vec2f) -> vec4f {
    return textureSampleLevel(ground, smooth_, p / u.view.xy, 0.0);
}

// The land by the river: wet at the waterline, in the evening light, and quiet
// behind text.
fn banks(p: vec2f) -> vec3f {
    let l = scene(p);
    let wet = exp(min(l.a, 0.0) / 6.0);
    let c = l.rgb * (1.0 - 0.50 * wet) + stream(p) * (0.16 * wet + 0.07 * exp(min(l.a, 0.0) / 40.0));
    return c * mix(1.22, 0.30, u.view.w);
}

// Colour of the river around `p`: a new one comes down from the top.
fn stream(p: vec2f) -> vec3f {
    let a = along(p).x + 46.0 * (noise(p / 30.0) - 0.5);
    return mix(u.old.rgb, u.base.rgb, smoothstep(0.0, 45.0, u.misc.z - a));
}

// Evening sky seen in the water: pale low down, dark overhead, soft clouds.
fn sky(r: vec3f, tint: vec3f) -> vec3f {
    let up = max(r.z, 0.0);
    let cloud = noise(r.xy * 3.2 + 7.0) * 0.6 + noise(r.xy * 7.5) * 0.4;
    var c = mix(vec3f(0.66, 0.76, 0.80), vec3f(0.07, 0.11, 0.14), pow(up, 0.42));
    c *= 0.65 + 0.75 * cloud;
    return c + tint * 0.18;
}

// ---------- the simulation ----------

fn solid(i: vec2i) -> bool {
    let p = (vec2f(i) + 0.5) * CELL;
    return scene(p).a < 0.0 || distance(p, u.view.xy * 0.5) < ROCK * u.misc.y;
}

fn cell(i: vec2i) -> vec4f {
    return textureLoad(flow, clamp(i, vec2i(0), vec2i(textureDimensions(flow)) - 1), 0);
}

// The flow at a fractional cell position.
fn between(c: vec2f) -> vec4f {
    return textureSampleLevel(flow, smooth_, c / vec2f(textureDimensions(flow)), 0.0);
}

fn bed(i: vec2i) -> f32 {
    let p = vec2f(i) * CELL;
    return 0.34 * noise(p / 23.0 + 8.0) + 0.16 * noise(p / 9.0);
}

// Distance to the sides of the window the river comes in from.
fn inlet(p: vec2f) -> f32 {
    return min(p.y, min(select(1e3, p.x, u.way.x > 0.15), select(1e3, u.view.x - p.x, u.way.x < -0.15)));
}

// Where the river comes in.
fn source(p: vec2f) -> bool {
    return inlet(p) < 3.0 && along(p).x < 0.0;
}

// Depth of the water coming in: one swell after another, no two alike.
fn swell(p: vec2f) -> f32 {
    let r = along(p);
    let t = u.view.z - (r.x + 262.0) / 210.0 + 0.22 * noise(vec2f(r.y / 38.0, u.view.z * 0.8));
    let big = pow(0.5 + 0.5 * sin(t * 8.3), 3.0) * (0.35 + 0.95 * noise(vec2f(t * 0.9, 3.0)));
    let small = 0.5 + 0.5 * sin(t * 19.0 + r.y * 0.07);
    return 0.80 + 0.95 * big + 0.20 * small;
}

// First half of a step: weight, slope and drag change the speed.
@fragment
fn push(in: Out) -> @location(0) vec4f {
    let i = vec2i(in.pos.xy);
    let p = in.pos.xy * CELL;
    if u.base.w > 0.5 {
        return vec4f(select(1.0, 0.18, u.misc.w > 0.5), u.way.xy * SPEED * 0.4, 0.0);
    }
    let me = cell(i);
    let x = vec2i(1, 0);
    let y = vec2i(0, 1);
    if solid(i) {
        // Not water, but smooth next to it.
        let near = (cell(i + x) + cell(i - x) + cell(i + y) + cell(i - y)) * 0.25;
        return vec4f(mix(near.x, 0.9, 0.06), 0.0, 0.0, near.w * 0.93);
    }
    if source(p) { return vec4f(me.x, u.way.xy * SPEED * (0.70 + 0.25 * me.x), me.w); }

    let dt = u.misc.x;
    let right = cell(i + x);
    let below = cell(i + y);
    let at_right = vec2f(me.y, 0.25 * (me.z + right.z + cell(i - y).z + cell(i + x - y).z));
    let at_below = vec2f(0.25 * (me.y + below.y + cell(i - x).y + cell(i - x + y).y), me.z);
    // Water brings its speed along.
    var a = between(in.pos.xy - at_right * dt / CELL).y;
    var b = between(in.pos.xy - at_below * dt / CELL).z;
    let lift = dt * WEIGHT / CELL;
    let top = me.x + bed(i);
    a += dt * PULL * u.way.xy.x - lift * (right.x + bed(i + x) - top);
    b += dt * PULL * u.way.xy.y - lift * (below.x + bed(i + y) - top);
    a /= 1.0 + dt * DRAG * length(at_right) / max(me.x, 0.3);
    b /= 1.0 + dt * DRAG * length(at_below) / max(me.x, 0.3);
    // A little stickiness keeps neighbouring cells together, more of it where
    // the water crashes into itself.
    let left = cell(i - x);
    let above = cell(i - y);
    let crash = clamp((left.y - me.y + above.z - me.z) / CELL * 0.006, 0.0, 0.05);
    let around = right.yz + below.yz + left.yz + above.yz - 4.0 * me.yz;
    a += (0.035 + crash) * around.x;
    b += (0.035 + crash) * around.y;
    if solid(i + x) { a = 0.0; }
    if solid(i + y) { b = 0.0; }
    return vec4f(me.x, clamp(vec2f(a, b), vec2f(-140.0), vec2f(140.0)), me.w);
}

// Second half: the water goes where it runs.
@fragment
fn level(in: Out) -> @location(0) vec4f {
    let i = vec2i(in.pos.xy);
    let p = in.pos.xy * CELL;
    let me = cell(i);
    if u.base.w > 0.5 || solid(i) { return me; }
    if source(p) { return vec4f(swell(p), me.yz, 0.0); }

    let dt = u.misc.x;
    let left = cell(i - vec2i(1, 0));
    let above = cell(i - vec2i(0, 1));
    let right = cell(i + vec2i(1, 0)).x;
    let below = cell(i + vec2i(0, 1)).x;
    let gone = me.y * select(right, me.x, me.y > 0.0) - left.y * select(me.x, left.x, left.y > 0.0)
        + me.z * select(below, me.x, me.z > 0.0) - above.z * select(me.x, above.x, above.z > 0.0);
    // White water where the flow runs into itself or into stone.
    let v = 0.5 * vec2f(me.y + left.y, me.z + above.z);
    let squeeze = (left.y - me.y + above.z - me.z) / CELL;
    let steep = length(vec2f(right - left.x, below - above.x)) / (2.0 * CELL);
    var h = me.x - dt / CELL * gone;
    // Smooth out single-cell spikes, but only between cells of water.
    var spread = 0.0;
    for (var k = 0; k < 4; k++) {
        let j = i + array(vec2i(1, 0), vec2i(-1, 0), vec2i(0, 1), vec2i(0, -1))[k];
        if !solid(j) { spread += cell(j).x - me.x; }
    }
    h += (0.035 + clamp(squeeze * 0.006, 0.0, 0.05)) * spread;
    var foam = between(in.pos.xy - v * dt / CELL).w * exp(-0.55 * dt);
    foam += dt * (clamp((squeeze - 1.6) * 0.75, 0.0, 9.0) + clamp((steep - 0.035) * 22.0, 0.0, 3.5));

    // It settles in just inside the window; that is no surf.
    if along(p).x < 0.0 { foam *= smoothstep(3.0, 30.0, inlet(p)); }

    for (var k = 0; k < 32; k++) {
        let s = u.splashes[k];
        if s.ink.w <= 0.0 || s.at.z > 0.07 { continue; }
        let d = distance(p, s.at.xy);
        h += dt * 26.0 * exp(-d * d / 70.0);
        foam += dt * 9.0 * exp(-d * d / 60.0);
    }
    return vec4f(clamp(h, 0.06, 2.3), me.yz, clamp(foam, 0.0, 1.4));
}

// Speed of the water at a point.
fn speed(p: vec2f) -> vec2f {
    return vec2f(between(p / CELL - vec2f(0.5, 0.0)).y, between(p / CELL - vec2f(0.0, 0.5)).z);
}

@fragment
fn step(in: Out) -> @location(0) vec4f {
    if u.base.w > 0.5 { return vec4f(u.base.rgb, 1.0); }
    // Four steps of the flow make one of the dye.
    let dt = u.misc.x * 4.0;
    let p = in.uv * u.view.xy;
    let from_ = p - speed(p) * dt;
    let clean = stream(p);
    var c = clean;
    if !source(p) {
        c = textureSampleLevel(dye, smooth_, from_ / u.view.xy, 0.0).rgb;
    }
    // Once the new colour has come past, what lingers in an eddy clears too.
    let passed = smoothstep(40.0, 110.0, u.misc.z - along(p).x);
    c = mix(c, clean, passed * (1.0 - exp(-0.45 * dt)));

    for (var i = 0; i < 32; i++) {
        let s = u.splashes[i];
        if s.ink.w <= 0.0 || s.at.z > 0.35 { continue; }
        let d = p - s.at.xy - speed(s.at.xy) * s.at.z * 0.8;
        let ragged = 0.62 + 0.76 * noise(d / (6.0 + s.at.w * 0.16) + f32(i) * 7.3);
        let reach = s.at.w * sqrt(s.at.z / 0.35) * ragged;
        c = mix(c, s.ink.rgb, 0.22 * smoothstep(1.0, 0.25, length(d) / max(reach, 0.5)));
    }
    return vec4f(c, 1.0);
}

// ---------- the picture ----------

// Depth and foam without the corners of the cells.
fn soft(p: vec2f) -> vec4f {
    let c = p / CELL;
    return 0.25 * (between(c + vec2f(0.55, 0.2)) + between(c + vec2f(-0.2, 0.55))
        + between(c + vec2f(-0.55, -0.2)) + between(c + vec2f(0.2, -0.55)));
}

// Ripples too small for the simulation, in points.
fn ripples(w: vec2f) -> f32 {
    let t = u.view.z;
    var q = w;
    var f = 0.17;
    var amp = 1.75;
    var sum = 0.0;
    var turn = 0.4;
    for (var i = 0; i < 9; i++) {
        let dir = vec2f(cos(turn), sin(turn));
        let x = dot(q, dir) * f - t * sqrt(f) * 6.0 + turn * 3.1;
        let up = exp(sin(x) - 1.0);
        q -= dir * up * cos(x) * 0.18 / f;
        sum += up * amp;
        amp *= 0.78;
        f *= 1.26;
        turn += 2.399;
    }
    return sum;
}

@fragment
fn fs(in: Out) -> @location(0) vec4f {
    // Fades in when the landscape has been painted.
    let there = smoothstep(0.0, 1.0, u.old.w);
    if there <= 0.0 { return vec4f(DARK, 1.0); }
    return vec4f(mix(DARK, picture(in.uv * u.view.xy), there), 1.0);
}

const DARK = vec3f(0.027, 0.063, 0.071);

fn picture(p: vec2f) -> vec3f {
    let t = u.view.z;
    let quiet = mix(1.0, 0.20, u.view.w);

    // Waves run up the stone and back.
    let f = soft(p);
    let bank = scene(p).a + clamp((f.x - 1.0) * 6.0, -3.0, 8.0);
    if bank < -1.0 { return banks(p); }

    let e = 1.5;
    var g = vec2f(soft(p + vec2f(e, 0.0)).x - soft(p - vec2f(e, 0.0)).x, soft(p + vec2f(0.0, e)).x - soft(p - vec2f(0.0, e)).x) / (2.0 * e) * 19.0;

    // Ripples and foam ride on the flow. Each picture of them is carried for a
    // moment, then fades into a fresh one.
    let v = speed(p);
    var small = vec2f(0.0);
    var lace = 0.0;
    for (var k = 0; k < 2; k++) {
        let turn = t / 0.9 + 0.5 * f32(k);
        let part = fract(turn);
        let q = p - v * (part - 0.5) * 0.9 + 37.0 * f32(k) + 13.7 * (floor(turn) % 64.0);
        let weight = 1.0 - abs(2.0 * part - 1.0);
        let h = ripples(q);
        small += weight * vec2f(ripples(q + vec2f(1.0, 0.0)) - h, ripples(q + vec2f(0.0, 1.0)) - h);
        let fold = q + 5.0 * vec2f(noise(q / 11.0), noise(q / 11.0 + 31.0));
        let cells = 0.50 * abs(noise(fold / 7.0) - 0.5) + 0.32 * abs(noise(fold / 3.1 + 9.0) - 0.5) + 0.18 * abs(noise(q / 2.1) - 0.5);
        lace += weight * (1.0 - smoothstep(0.0, 0.26, cells));
    }
    lace = smoothstep(0.12, 0.78, lace);
    let rough = 0.45 + 0.65 * smoothstep(20.0, 150.0, length(v)) + 0.4 * f.w;
    if along(p).x < 0.0 { g *= smoothstep(4.0, 20.0, inlet(p)); }
    g = (g + small * rough) * mix(1.0, 0.55, u.view.w);
    let n = normalize(vec3f(-g, 1.0));

    // Water mirrors more the flatter you look at it.
    let facing = max(dot(n, EYE), 0.0);
    let mirror = 0.03 + 0.97 * pow(1.0 - facing, 5.0);
    let back = reflect(-EYE, n);
    let light = normalize(vec3f(u.sun.xy, 0.50));

    // What comes from below: dark and clear, brighter where a crest is thin.
    let col = textureSampleLevel(dye, smooth_, (p + g * 7.0) / u.view.xy, 0.0).rgb;
    let crest = clamp((f.x - 0.55) / 1.7, 0.0, 1.0);
    let through = pow(max(dot(n, normalize(light + EYE * 0.4)), 0.0), 2.0);
    var c = col * (0.25 + 0.52 * through) * (0.60 + 0.70 * crest);
    c += (col * 1.3 + vec3f(0.0, 0.035, 0.04)) * crest * (0.24 + 0.60 * through);
    // The stream bed shows where the water is thin.
    let shallow = max(exp(-max(bank, 0.0) / 11.0) * 0.7, 0.6 * smoothstep(0.5, 0.1, f.x));
    c = mix(c, scene(p + g * 10.0).rgb * 0.62 + col * 0.30, shallow);

    c = mix(c, sky(back, col), clamp(mirror * 1.5, 0.0, 1.0));
    let shine = max(dot(back, light), 0.0);
    c += vec3f(1.0, 0.97, 0.90) * (pow(shine, 160.0) * 0.36 + pow(shine, 18.0) * 0.13) * quiet;

    // Foam: solid where the water breaks, torn to lace as it thins out.
    let edge = exp(-max(bank - 1.0, 0.0) / 3.5) * 0.18;
    // It churns against the button, most where a wave hits it.
    let off = distance(p, u.view.xy * 0.5) - ROCK * u.misc.y;
    let churn = exp(-max(off, 0.0) / 6.0) * u.misc.y * (0.20 + 0.55 * smoothstep(0.7, 1.7, f.x));
    let surf = mix(0.35 + 0.65 * noise(p / 9.0 + t * 0.7), 1.0, smoothstep(2.0, 12.0, bank));
    let amount = clamp(pow(f.w, 0.8) * 0.92 * surf + edge + churn, 0.0, 1.12);
    let foam = clamp(smoothstep(0.95 - amount, 1.85 - amount * 0.80, lace), 0.0, 1.0);
    let white = vec3f(0.80, 0.85, 0.86) * (0.50 + 0.50 * max(dot(n, light), 0.0)) + col * 0.14;
    c = mix(c, white, foam * mix(0.90, 0.25, u.view.w));

    // Dimmer behind text.
    c = clamp(c, vec3f(0.0), vec3f(1.0)) * mix(1.0, 0.48, u.view.w);
    return mix(banks(p), c, smoothstep(-1.0, 0.8, bank));
}
