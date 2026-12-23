//! Runs `water.wgsl` on the graphics card as the window's background.

use std::sync::Mutex;

use eframe::egui::{Color32, PaintCallbackInfo, Rect, Shape};
use eframe::egui_wgpu::{Callback, CallbackResources, CallbackTrait, RenderState, ScreenDescriptor};
use eframe::wgpu;

/// Splashes the shader handles at once.
const MAX: usize = 32;
/// Vectors in the shader's `Params` before the splashes.
const HEAD: usize = 17;
const FLOATS: usize = 4 * (HEAD + 2 * MAX);
/// The ones among them that say what the landscape looks like.
const SCENERY: std::ops::Range<usize> = 16..4 * HEAD;
/// Size of the dye picture, about one pixel per point.
const DYE: [u32; 2] = [340, 430];
/// Size of the picture of the landscape, sharp on dense screens too.
const LAND: [u32; 2] = [DYE[0] * 2, DYE[1] * 2];
/// Rows of it painted per frame. All at once would keep the graphics card busy
/// for too long.
const ROWS: u32 = 20;
/// Frames it takes to fade in once painted.
const FADE: u32 = 24;
/// The flow is simulated in cells of 2 by 2 points (`CELL` in water.wgsl), in
/// this many steps per step of the dye.
const FLOW: [u32; 2] = [DYE[0] / 2, DYE[1] / 2];
const FLOW_STEPS: u32 = 4;
/// One step of the dye, in seconds, and the most to run per frame.
const STEP: f32 = 1.0 / 60.0;
const MAX_STEPS: u32 = 6;
/// A splash has become part of the water by this age.
const LIFE: f32 = 0.5;
/// A new colour comes down the river at this speed, in points per second, from
/// this far above the button.
const FRONT: f32 = 115.0;
const TOP: f32 = -290.0;

/// Something that fell into the water.
struct Splash {
    /// In points from the top left of the water.
    pos: [f32; 2],
    age: f32,
    /// Radius the ink reaches.
    size: f32,
    color: Color32,
}

/// Where the river runs, and through what. Different every time.
#[derive(Clone, Copy)]
struct Land {
    /// Direction it runs in: down, more or less to a side.
    dir: [f32; 2],
    /// Half its width, how far it swings to the sides, how tightly it bends, and
    /// where the bends begin.
    width: f32,
    swing: f32,
    bend: f32,
    phase: f32,
    seed: f32,
    boulders: f32,
    /// From `sand` to `lie` in the shader's `Params`.
    look: [[f32; 4]; 11],
}

/// A colour as lightness and two opponent axes (OKLab), which mix the way the
/// eye expects.
type Lab = [f32; 3];

/// By lightness, strength, and hue in degrees: 30 red, 60 orange, 100 yellow,
/// 140 green, 250 blue, 330 pink.
fn lch(l: f32, c: f32, hue: f32) -> Lab {
    let (sin, cos) = hue.to_radians().sin_cos();
    [l, c * cos, c * sin]
}

fn mix(a: Lab, b: Lab, t: f32) -> Lab {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// As red, green and blue for the shader.
fn rgb([l, a, b]: Lab) -> [f32; 3] {
    let cube = |x: f32| x * x * x;
    let l_ = cube(l + 0.396_337_78 * a + 0.215_803_76 * b);
    let m_ = cube(l - 0.105_561_346 * a - 0.063_854_17 * b);
    let s_ = cube(l - 0.089_484_18 * a - 1.291_485_5 * b);
    [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ]
    .map(|x| {
        let x = x.clamp(0.0, 1.0);
        if x < 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
    })
}

/// 0 below `from`, 1 above `to`, and smooth in between.
fn ramp(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Numbers from 0 to 1 (SplitMix64).
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u32 << 24) as f32
    }

    fn within(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.roll()
    }
}

impl Land {
    /// Made from a random number, and nothing like `last`.
    fn random(random: u64, last: Option<&Self>) -> Self {
        let mut dice = Dice(random);
        let mut land = Self::roll(&mut dice);
        for _ in 0..40 {
            if last.is_none_or(|l| land.unlike(l) > 0.22) {
                break;
            }
            land = Self::roll(&mut dice);
        }
        land
    }

    /// How different two of them look: mostly their ground, then their shapes.
    fn unlike(&self, other: &Self) -> f32 {
        let far = |row: usize| (0..3).map(|i| (self.look[row][i] - other.look[row][i]).powi(2)).sum::<f32>().sqrt();
        far(1) + 0.5 * far(2) + 0.5 * far(3) + 0.15 * (self.look[4][3] - other.look[4][3]).abs()
    }

    /// Nothing here is a finished design. A climate is rolled first and the land
    /// follows from it, so that whatever comes out could be a real place.
    fn roll(dice: &mut Dice) -> Self {
        // Up to 48 degrees off straight down.
        let angle = dice.within(-0.84, 0.84);

        let heat = dice.roll();
        let wet = dice.roll();
        let volcanic = ramp(0.60, 0.95, dice.roll());
        let cold = ramp(0.36, 0.12, heat);
        let dry = ramp(0.55, 0.20, wet) * (1.0 - cold);
        // Minerals and seasons turn the colours away from the usual ones: mostly
        // a little, now and then a lot, but hardly towards the turquoise of the water.
        let odd = dice.within(-1.0, 1.0);
        let turn = if odd > 0.0 { 20.0 * odd } else { 28.0 * odd + 62.0 * odd.powi(5) };

        // Stone: grey, rusty where it is hot and dry, dark from a volcano.
        let stone = lch(dice.within(0.36, 0.54), dice.within(0.004, 0.030), dice.within(0.0, 360.0));
        let rust = lch(dice.within(0.38, 0.50), dice.within(0.045, 0.088), dice.within(34.0, 68.0));
        let ash = lch(dice.within(0.25, 0.31), 0.012, dice.within(200.0, 330.0));
        let rock = mix(mix(stone, rust, dry * ramp(0.35, 0.75, heat)), ash, volcanic);

        // Open ground: grass or moss, dry earth, or snow.
        let grass = lch(dice.within(0.33, 0.45), dice.within(0.045, 0.080), 124.0 + turn);
        let earth = lch(dice.within(0.42, 0.57), dice.within(0.035, 0.080), 62.0 + 0.6 * turn);
        let snow = lch(dice.within(0.59, 0.66), dice.within(0.010, 0.026), dice.within(215.0, 285.0));
        let turf = mix(mix(grass, earth, dry), mix(rock, grass, 0.25 * wet), 0.85 * volcanic);
        let turf = mix(turf, snow, cold * (1.0 - 0.5 * volcanic));

        let bare = mix(rock, lch(0.66, 0.030, 80.0), 0.38);
        let high = mix(bare, lch(0.66, 0.016, 250.0), cold);
        let sand = mix(mix(rock, lch(0.54, 0.042, 80.0), 0.5), ash, 0.8 * volcanic);

        // Plants need water. In autumn they turn, in spring some of them bloom.
        let grown = ramp(0.28, 0.80, wet) * (1.0 - 0.75 * volcanic);
        let season = dice.roll();
        let autumn = ramp(0.70, 0.86, season) * (1.0 - cold);
        let bloom = ramp(0.20, 0.08, season) * (1.0 - cold);
        let green = lch(dice.within(0.28, 0.38), dice.within(0.050, 0.080), 138.0 + turn);
        let leaf = mix(green, lch(0.40, 0.085, dice.within(35.0, 75.0)), 0.75 * autumn);
        let tips = mix(
            mix(lch(0.42, 0.075, 122.0 + turn), lch(0.49, 0.092, dice.within(42.0, 88.0)), autumn),
            lch(0.64, 0.075, dice.within(-45.0, 20.0)),
            bloom,
        );

        let glow = volcanic * ramp(0.45, 0.70, heat);
        let ember = rgb(lch(0.68, 0.19, 48.0 + 0.5 * turn));

        // From the upper left or right, or hills would look like holes.
        let side = if dice.roll() < 0.5 { -1.0 } else { 1.0 };
        let (x, y) = (side * dice.within(0.35, 0.88)).sin_cos();
        let up = dice.within(0.55, 0.74);
        let flat = (1.0 - up * up).sqrt();
        let evening = dice.roll();
        let light = [1.42 + 0.10 * evening, 1.36 - 0.10 * evening, 1.26 - 0.32 * evening];

        let steep = dice.roll();
        let (lie_x, lie_y) = dice.within(0.0, std::f32::consts::PI).sin_cos();
        let height = 32.0 + 38.0 * steep;
        let steps = ramp(0.45, 0.9, dice.roll()) * (0.25 + 0.65 * dry);
        let columns = ramp(0.72, 0.95, dice.roll()) * (0.45 + 0.55 * volcanic.max(cold));
        let with = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
        Self {
            dir: [angle.sin(), angle.cos()],
            width: dice.within(60.0, 86.0),
            swing: dice.within(14.0, 44.0),
            bend: dice.within(0.013, 0.025),
            phase: dice.within(0.0, std::f32::consts::TAU),
            seed: (dice.roll() * 400.0).floor() / 4.0,
            boulders: dice.within(1.6, 6.4).round(),
            look: [
                with(rgb(sand), dice.roll()),
                with(rgb(turf), dice.within(50.0, 108.0)),
                with(rgb(rock), height),
                with(rgb(high), 26.0 + height * dice.within(0.55, 0.85) - 42.0 * cold),
                with(rgb(leaf), grown),
                with(rgb(tips), dice.within(0.80, 1.45)),
                with([ember[0] * 1.2, ember[1], ember[2]], glow),
                [x * flat, -y * flat, up, steps],
                with(light, dice.within(0.60, 1.08)),
                [
                    ramp(0.05, 0.6, dice.roll()),
                    0.35 + 0.75 * dry,
                    ramp(0.55, 0.25, heat + 0.3 * dice.roll()),
                    columns,
                ],
                [lie_x, lie_y, dice.within(0.62, 1.0), dice.within(0.75, 1.35)],
            ],
        }
    }

    /// Half the river's width, and how far its middle is off to the side, `a`
    /// points downstream of the button; `course` in water.wgsl must match.
    fn course(&self, a: f32) -> (f32, f32) {
        let near = (-a * a / 19600.0).exp();
        (self.width + (126.0 - self.width) * near, self.swing * (a * self.bend + self.phase).sin() * (1.0 - near))
    }

    /// The nearest spot well inside the river.
    fn to_water(self, pos: [f32; 2]) -> [f32; 2] {
        let (x, y) = (pos[0] - DYE[0] as f32 / 2.0, pos[1] - DYE[1] as f32 / 2.0);
        let [dx, dy] = self.dir;
        let (a, b) = (x * dx + y * dy, y * dx - x * dy);
        let (half, mid) = self.course(a);
        let room = half - 26.0;
        let shift = (b - mid).clamp(-room, room) + mid - b;
        [pos[0] - shift * dy, pos[1] + shift * dx]
    }
}

/// A random number, from the seed the standard library gives its hash maps.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    RandomState::new().build_hasher().finish()
}

/// The river's state between frames.
pub struct River {
    land: Land,
    time: f32,
    owed: f32,
    steps: u32,
    splashes: Vec<Splash>,
    /// Whether the pictures have been filled once.
    started: bool,
    flood: bool,
    /// Start with a nearly empty bed, so that the river comes rushing in.
    dry: bool,
    /// Colour running in, the one it replaces, and how far down it has come.
    base: Color32,
    old: Color32,
    front: f32,
    /// Frames since the landscape was chosen.
    frames: u32,
}

impl Default for River {
    fn default() -> Self {
        static LAST: Mutex<Option<Land>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap();
        let land = Land::random(random(), last.as_ref());
        *last = Some(land);
        Self::through(land)
    }
}

impl River {
    fn through(land: Land) -> Self {
        Self {
            land,
            time: 0.0,
            owed: 0.0,
            steps: 0,
            splashes: Vec::new(),
            started: false,
            flood: false,
            dry: false,
            base: Color32::BLACK,
            old: Color32::BLACK,
            front: 0.0,
            frames: 0,
        }
    }

    /// Whether the landscape still needs frames to be painted.
    pub fn settling(&self) -> bool {
        self.frames <= LAND[1].div_ceil(ROWS) + FADE
    }

    /// Lets ink of `color` fall in, spreading to `size` points. Beside the stream
    /// it goes to the water's edge.
    pub fn drop_ink(&mut self, pos: [f32; 2], size: f32, color: Color32) {
        if self.splashes.len() >= MAX {
            // The oldest makes room; its ink is in the water already.
            self.splashes.remove(0);
        }
        self.splashes.push(Splash { pos: self.land.to_water(pos), age: 0.0, size, color });
    }

    /// Moves on by `dt` seconds with `base` running in at the top. When not
    /// `alive` the water is a still colour.
    pub fn advance(&mut self, dt: f32, alive: bool, base: Color32) {
        self.frames = self.frames.saturating_add(1);
        self.flood = !alive || !self.started;
        self.dry = alive;
        if self.flood {
            (self.base, self.old, self.front) = (base, base, -TOP);
        } else if base != self.base {
            // What the river mostly looks like now is what runs out.
            let mostly_new = self.front > 0.0;
            self.old = if mostly_new { self.base } else { self.old };
            (self.base, self.front) = (base, TOP);
        }
        self.front = (self.front + dt * FRONT).min(-2.0 * TOP);
        self.started = true;
        if !alive {
            self.splashes.clear();
            self.steps = 1;
            return;
        }
        // The pattern starts over once an hour, before numbers get too coarse.
        self.time = (self.time + dt) % 3600.0;
        self.owed = (self.owed + dt).min(STEP * MAX_STEPS as f32);
        self.steps = (self.owed / STEP) as u32;
        self.owed -= self.steps as f32 * STEP;
        if self.flood {
            self.steps = self.steps.max(1);
        }
        self.splashes.iter_mut().for_each(|s| s.age += dt);
        self.splashes.retain(|s| s.age < LIFE);
    }

    /// The river filling `rect`. `calm` 0 to 1 quiets it behind text, `rock`
    /// 0 to 1 makes the round button stand in it.
    pub fn shape(&self, rect: Rect, calm: f32, rock: f32) -> Shape {
        Shape::Callback(Callback::new_paint_callback(rect, self.frame(rect, calm, rock)))
    }

    fn frame(&self, rect: Rect, calm: f32, rock: f32) -> Frame {
        let rgb = |c: Color32| [c.r(), c.g(), c.b()].map(|v| v as f32 / 255.0);
        let mut f = [0.0; FLOATS];
        f[..4].copy_from_slice(&[rect.width(), rect.height(), self.time, calm]);
        f[4..7].copy_from_slice(&rgb(self.base));
        f[7] = self.flood as u8 as f32;
        f[8..12].copy_from_slice(&[STEP / FLOW_STEPS as f32, rock, self.front, self.dry as u8 as f32]);
        f[12..15].copy_from_slice(&rgb(self.old));
        let land = &self.land;
        f[16..24].copy_from_slice(&[
            land.dir[0], land.dir[1], land.width, land.swing, land.bend, land.phase, land.seed, land.boulders,
        ]);
        f[24..SCENERY.end].copy_from_slice(land.look.as_flattened());
        for (i, s) in self.splashes.iter().enumerate() {
            let slot = &mut f[4 * HEAD + i * 8..][..8];
            slot[..4].copy_from_slice(&[s.pos[0], s.pos[1], s.age, s.size]);
            slot[4..7].copy_from_slice(&rgb(s.color));
            slot[7] = 1.0;
        }
        Frame { params: f, steps: self.steps }
    }
}

struct Gpu {
    paint: wgpu::RenderPipeline,
    push: wgpu::RenderPipeline,
    level: wgpu::RenderPipeline,
    step: wgpu::RenderPipeline,
    draw: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    /// The dye and the flow, each twice: one is read while the other is written.
    dye: [wgpu::TextureView; 2],
    flow: [wgpu::TextureView; 2],
    /// The landscape, what it was painted for, and what its shader may read.
    land: wgpu::TextureView,
    painted: Option<[f32; SCENERY.end - SCENERY.start]>,
    /// Rows of it painted so far, and frames shown since.
    rows: u32,
    shown: u32,
    land_bind: wgpu::BindGroup,
    /// By the dye and the flow to read.
    binds: [[wgpu::BindGroup; 2]; 2],
    newest_dye: usize,
    newest_flow: usize,
}

/// Compiles the shaders once. Call before the first `shape`.
pub fn install(state: &RenderState) {
    let gpu = Gpu::new(&state.device, state.target_format);
    state.renderer.write().callback_resources.insert(gpu);
}

impl Gpu {
fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
    let shader = device.create_shader_module(wgpu::include_wgsl!("water.wgsl"));
    let format = wgpu::TextureFormat::Rgba16Float;
    let params = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("water"),
        size: (FLOATS * size_of::<f32>()) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let picture = wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("water"),
        entries: &[
            entry(
                0,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(1, picture),
            entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            entry(3, picture),
            entry(4, picture),
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("water"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = |entry_point, target: wgpu::TextureFormat| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("water"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(entry_point),
                targets: &[Some(target.into())],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let blank = |[width, height]: [u32; 2]| {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("water"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        texture.create_view(&Default::default())
    };
    let (dye, flow, land) = ([0, 1].map(|_| blank(DYE)), [0, 1].map(|_| blank(FLOW)), blank(LAND));
    let bind = |dye, flow, land| {
        let picture = wgpu::BindingResource::TextureView;
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: picture(dye) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
                wgpu::BindGroupEntry { binding: 3, resource: picture(flow) },
                wgpu::BindGroupEntry { binding: 4, resource: picture(land) },
            ],
        })
    };
    let binds = [0, 1].map(|d| [0, 1].map(|f| bind(&dye[d], &flow[f], &land)));
    // A picture can't be read while it is painted; anything else fills the slot.
    let land_bind = bind(&dye[0], &flow[0], &dye[1]);
    Self {
        paint: pipeline("land", format),
        push: pipeline("push", format),
        level: pipeline("level", format),
        step: pipeline("step", format),
        draw: pipeline("fs", target_format),
        params,
        dye,
        flow,
        land,
        painted: None,
        rows: 0,
        shown: 0,
        land_bind,
        binds,
        newest_dye: 0,
        newest_flow: 0,
    }
}

fn show(&self, pass: &mut wgpu::RenderPass<'_>) {
    pass.set_pipeline(&self.draw);
    pass.set_bind_group(0, &self.binds[self.newest_dye][self.newest_flow], &[]);
    pass.draw(0..3, 0..1);
}

/// Paints the next bit of the landscape, or moves the water on.
fn advance(&mut self, frame: &Frame, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder) {
        let land = frame.params[SCENERY].try_into().ok();
        if self.painted != land {
            (self.painted, self.rows, self.shown) = (land, 0, 0);
        }
        // The river waits for its landscape, then starts from the beginning.
        let ready = self.rows >= LAND[1];
        let mut params = frame.params;
        let mut steps = if ready { frame.steps } else { 0 };
        if ready && self.shown == 0 {
            params[7] = 1.0;
            steps = steps.max(1);
        }
        self.shown += (ready && self.shown < FADE) as u32;
        params[15] = self.shown as f32 / FADE as f32;
        let bytes: Vec<u8> = params.iter().flat_map(|f| f.to_le_bytes()).collect();
        queue.write_buffer(&self.params, 0, &bytes);
        if !ready {
            let to = (self.rows + ROWS).min(LAND[1]);
            fill(encoder, &self.land, &self.paint, &self.land_bind, Some(self.rows..to));
            self.rows = to;
        }
        for _ in 0..steps {
            for _ in 0..FLOW_STEPS {
                for pipeline in [&self.push, &self.level] {
                    let next = 1 - self.newest_flow;
                    let bind = &self.binds[self.newest_dye][self.newest_flow];
                    fill(encoder, &self.flow[next], pipeline, bind, None);
                    self.newest_flow = next;
                }
            }
            let next = 1 - self.newest_dye;
            fill(encoder, &self.dye[next], &self.step, &self.binds[self.newest_dye][self.newest_flow], None);
            self.newest_dye = next;
        }
}
}

/// Runs one shader over a picture, or over some `rows` of the landscape.
fn fill(
    encoder: &mut wgpu::CommandEncoder,
    to: &wgpu::TextureView,
    with: &wgpu::RenderPipeline,
    bind: &wgpu::BindGroup,
    rows: Option<std::ops::Range<u32>>,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("water step"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: to,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    });
    pass.set_pipeline(with);
    pass.set_bind_group(0, bind, &[]);
    if let Some(rows) = rows {
        pass.set_scissor_rect(0, rows.start, LAND[0], rows.len() as u32);
    }
    pass.draw(0..3, 0..1);
}

struct Frame {
    params: [f32; FLOATS],
    steps: u32,
}

impl CallbackTrait for Frame {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(gpu) = resources.get_mut::<Gpu>() else { return Vec::new() };
        gpu.advance(self, queue, encoder);
        Vec::new()
    }

    fn paint(&self, _info: PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        if let Some(gpu) = resources.get::<Gpu>() {
            gpu.show(pass);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spamming_drops_keeps_the_newest() {
        let mut river = River::default();
        for i in 0..500 {
            river.drop_ink([170.0, 215.0 + i as f32 / 100.0], 20.0, Color32::RED);
        }
        assert_eq!(river.splashes.len(), MAX);
        assert!((river.splashes.last().unwrap().pos[1] - 219.99).abs() < 0.01);
    }

    #[test]
    fn ink_on_land_goes_into_the_river() {
        for i in 0..500u64 {
            let land = Land::random(i.wrapping_mul(0x9E37_79B9_7F4A_7C15), None);
            for corner in [[0.0, 0.0], [340.0, 0.0], [0.0, 430.0], [340.0, 430.0], [170.0, 215.0]] {
                let [x, y] = land.to_water(corner);
                let (x, y) = (x - 170.0, y - 215.0);
                let [dx, dy] = land.dir;
                let (half, mid) = land.course(x * dx + y * dy);
                assert!((y * dx - x * dy - mid).abs() < half - 25.0, "{corner:?}");
            }
        }
    }

    fn lands(n: u64) -> impl Iterator<Item = Land> {
        (0..n).map(|i| Land::random(i, None))
    }

    #[test]
    fn every_landscape_is_in_bounds() {
        for land in lands(5000) {
            assert!(land.dir[1] > 0.6 && (2.0..=6.0).contains(&land.boulders));
            for (row, colour) in land.look[..7].iter().enumerate() {
                assert!(colour.iter().all(|v| v.is_finite()));
                let light = colour[..3].iter().sum::<f32>() / 3.0;
                assert!((0.0..0.80).contains(&light), "row {row}: {colour:?}");
            }
            let sun = land.look[7];
            assert!(sun[1] < -0.3 && (sun[..3].iter().map(|v| v * v).sum::<f32>() - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn landscapes_are_all_different() {
        let all: Vec<Land> = lands(1000).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(all[..i].iter().all(|b| a.look != b.look));
            assert!(Land::random(i as u64 + 7777, Some(a)).unlike(a) > 0.22);
        }
    }

    /// Draws rivers without a window, to look at many landscapes at once:
    /// `RIVERS=first,count,colour,scale,calm` and `RIVERS_OUT=folder`. Writes raw RGBA.
    #[test]
    #[ignore = "draws pictures"]
    fn draw_rivers() {
        let v: Vec<f32> = std::env::var("RIVERS").unwrap().split(',').map(|v| v.parse().unwrap()).collect();
        let [first, count, colour, scale, calm] = v[..] else { panic!("five numbers") };
        let out = std::env::var("RIVERS_OUT").unwrap();
        let base = [Color32::from_rgb(0x07, 0x64, 0x4C), Color32::from_rgb(0x74, 0x46, 0x08), Color32::from_rgb(0x6E, 0x16, 0x24)][colour as usize];
        let size = DYE.map(|v| (v as f32 * scale) as u32);
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let instance = wgpu::Instance::default();
        let adapter = rt.block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = rt.block_on(adapter.request_device(&Default::default())).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let row = (size[0] * 4).next_multiple_of(256);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * size[1]) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut gpu = Gpu::new(&device, format);
        let rect = Rect::from_min_size(Default::default(), eframe::egui::vec2(DYE[0] as f32, DYE[1] as f32));
        for seed in first as u64..(first + count) as u64 {
            let mut river = River::through(Land::random(seed, None));
            for n in 0..LAND[1].div_ceil(ROWS) + 260 {
                river.advance(1.0 / 60.0, true, base);
                let mut encoder = device.create_command_encoder(&Default::default());
                gpu.advance(&river.frame(rect, calm, 1.0), &queue, &mut encoder);
                queue.submit([encoder.finish()]);
                if n % 8 == 0 {
                    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                }
            }
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Default::default(),
                    })],
                    ..Default::default()
                });
                gpu.show(&mut pass);
            }
            encoder.copy_texture_to_buffer(
                texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
                },
                texture.size(),
            );
            queue.submit([encoder.finish()]);
            buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let bytes: Vec<u8> = {
                let all = buffer.slice(..).get_mapped_range().unwrap();
                all.chunks(row as usize).flat_map(|r| r[..size[0] as usize * 4].to_vec()).collect()
            };
            buffer.unmap();
            std::fs::write(format!("{out}/{seed}.rgba"), bytes).unwrap();
        }
    }

    #[test]
    fn a_long_pause_does_not_pile_up_work() {
        let mut river = River::default();
        river.drop_ink([0.0, 0.0], 20.0, Color32::RED);
        river.advance(60.0, true, Color32::RED);
        assert!(river.steps <= MAX_STEPS && river.splashes.is_empty());
    }

    #[test]
    fn a_new_colour_starts_at_the_top() {
        let mut river = River::default();
        river.advance(0.1, true, Color32::RED);
        river.advance(0.1, true, Color32::GREEN);
        assert_eq!((river.old, river.base), (Color32::RED, Color32::GREEN));
        assert!(river.front < -250.0);
        // Changing again at once must not flash the colour that never arrived.
        river.advance(0.1, true, Color32::BLUE);
        assert_eq!((river.old, river.base), (Color32::RED, Color32::BLUE));
        for _ in 0..80 {
            river.advance(0.1, true, Color32::BLUE);
        }
        assert!(river.front > 262.0);
    }
}
