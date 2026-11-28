//! The rules of a run. Nothing here knows how the run is drawn.

use std::ops::Range;

use bevy::prelude::*;
use rand::{Rng, seq::IndexedRandom};

use crate::{PausableSystems, screens::Screen};

pub const ARENA: Vec2 = vec2(1280.0, 720.0);
pub const CORE_RADIUS: f32 = 22.0;
const CORE_HEALTH: u8 = 10;
const SPAWN_MARGIN: f32 = 24.0;
const SPAWN_INSET: f32 = 80.0;
const GROUP_SPREAD: f32 = 34.0;
const FIRST_GROUP_SECS: f32 = 1.0;
const GROUP_GAP_SECS: Range<f32> = 2.2..3.8;
const GAP_SHRINK_PER_WAVE: f32 = 0.06;
const MIN_GAP_SCALE: f32 = 0.45;
const TOGETHER_FROM_WAVE: u32 = 4;
const TOGETHER_CHANCE: f64 = 0.35;
const OPPOSITE_SIDE_CHANCE: f64 = 0.7;
const RUSH_AFTER_SECS: f32 = 20.0;
const RUSH_FACTOR: f32 = 3.0;
const WALL_MARGIN: f32 = 12.0;
const WALL_BOUNCE: f32 = 0.3;
const DRIFT_ACCEL: f32 = 70.0;
const HOLE_RADIUS: f32 = 240.0;
const HOLE_PULL: f32 = 90000.0;
const HOLE_SOFTENING: f32 = 60.0;
const REPEL_ACCEL: f32 = 26000.0;
const REPEL_SOFTENING: f32 = 30.0;
const DRAG_HELD: f32 = 0.25;
const DRAG_RELEASED: f32 = 0.9;
const MAX_SPEED: f32 = 900.0;
const KILL_SPEED: f32 = 170.0;
const SLAM_IMPULSE: f32 = 520.0;
const SLAM_FULL_SECS: f32 = 0.8;
const SLAM_MIN_STRENGTH: f32 = 0.35;
const SLAM_KILL_SECS: f32 = 0.8;
const BLAST_CORE_DAMAGE: u8 = 2;
const COMBO_SECS: f32 = 0.7;
const KILL_SCORE: u32 = 10;
const CLEAR_SECS: f32 = 0.8;
const OFFERED_MODS: usize = 3;

pub(super) fn plugin(app: &mut App) {
    app.add_sub_state::<RunPhase>();
    app.init_resource::<BlackHole>();
    app.init_resource::<Feedback>();
    app.add_systems(OnEnter(Screen::Gameplay), start_run);
    app.add_systems(
        OnTransition {
            exited: RunPhase::Over,
            entered: RunPhase::Playing,
        },
        start_run,
    );
    app.add_systems(
        FixedUpdate,
        (
            tick_run,
            spawn_wave_groups,
            apply_slam,
            apply_forces,
            integrate,
            bounce_walls,
            collide_enemies,
            collide_core,
            resolve_deaths,
            advance_phase,
        )
            .chain()
            .in_set(PausableSystems)
            .run_if(in_state(RunPhase::Playing)),
    );
}

#[derive(SubStates, Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
#[source(Screen = Screen::Gameplay)]
pub enum RunPhase {
    #[default]
    Playing,
    Pick,
    Over,
}

/// Where the player holds the black hole, in world space.
#[derive(Resource, Default)]
pub struct BlackHole {
    pub pos: Vec2,
    pub active: bool,
    pub hold_secs: f32,
    /// Strength of a slam queued by letting go, taken by the next fixed step.
    pub slam: Option<f32>,
}

impl BlackHole {
    /// Records one frame of input. Letting go queues a slam scaled by how long the hole was held.
    pub fn hold(&mut self, held: bool, dt: f32) {
        if held {
            self.hold_secs += dt;
        } else if self.active {
            self.slam = Some((self.hold_secs / SLAM_FULL_SECS).clamp(SLAM_MIN_STRENGTH, 1.0));
            self.hold_secs = 0.0;
        }
        self.active = held;
    }

    pub fn grabs(&self, pos: Vec2, radius: f32) -> bool {
        self.active && self.pos.distance(pos) < radius
    }
}

#[derive(Resource)]
pub struct Run {
    pub elapsed: f32,
    pub score: u32,
    pub kills: u32,
    pub wave_kills: u32,
    pub combo: u32,
    combo_timer: Timer,
    pub wave: u32,
    pub plan: WavePlan,
    clear_timer: f32,
    pub mods: Mods,
    pub offered: Vec<&'static ModDef>,
}

impl Run {
    /// Clearing an even-numbered wave gives back one core health.
    pub fn clear_heals(&self) -> bool {
        self.wave.is_multiple_of(2)
    }
}

/// When, where and what each group of the current wave enters.
pub struct WavePlan {
    groups: Vec<Group>,
    next: usize,
    pub started_at: f32,
    last_spawn_at: f32,
}

#[derive(Clone, Copy)]
struct Group {
    at: f32,
    n: u32,
    side: Side,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

impl Side {
    const ALL: [Side; 4] = [Side::Top, Side::Right, Side::Bottom, Side::Left];

    /// One quarter turn is the adjacent side, two is the opposite side.
    fn turned(self, quarters: usize) -> Side {
        Self::ALL[(self as usize + quarters) % 4]
    }

    fn edge_point(self, rng: &mut impl Rng) -> Vec2 {
        let half = ARENA / 2.0;
        let out = half + SPAWN_MARGIN;
        let x = rng.random_range(SPAWN_INSET - half.x..half.x - SPAWN_INSET);
        let y = rng.random_range(SPAWN_INSET - half.y..half.y - SPAWN_INSET);
        match self {
            Side::Top => vec2(x, out.y),
            Side::Right => vec2(out.x, y),
            Side::Bottom => vec2(x, -out.y),
            Side::Left => vec2(-out.x, y),
        }
    }
}

impl WavePlan {
    fn new(wave: u32, now: f32, rng: &mut impl Rng) -> Self {
        let kinds: Vec<Kind> = Kind::ALL
            .into_iter()
            .filter(|kind| kind.def().from_wave <= wave)
            .collect();
        let gap_scale = (1.0 - GAP_SHRINK_PER_WAVE * (wave - 1) as f32).max(MIN_GAP_SCALE);
        let mut left = 4 + 3 * (wave - 1);
        let mut side = Side::ALL[rng.random_range(0..4)];
        let mut at = FIRST_GROUP_SECS;
        let mut groups = Vec::new();
        while left > 0 {
            let n = left.min(if wave == 1 {
                2
            } else {
                rng.random_range(2..=4)
            });
            let kind = *kinds
                .choose_weighted(rng, |kind| kind.def().weight)
                .expect("normals can always appear");
            groups.push(Group { at, n, side, kind });
            left -= n;
            // Wave 1 turns to the adjacent side so "between the groups" is a corner, not the core.
            let opposite = wave > 1 && rng.random_bool(OPPOSITE_SIDE_CHANCE);
            side = side.turned(if opposite { 2 } else { 1 });
            let together = wave >= TOGETHER_FROM_WAVE && rng.random_bool(TOGETHER_CHANCE);
            if !together {
                at += rng.random_range(GROUP_GAP_SECS) * gap_scale;
            }
        }
        Self {
            groups,
            next: 0,
            started_at: now,
            last_spawn_at: now,
        }
    }

    pub fn exhausted(&self) -> bool {
        self.next == self.groups.len()
    }

    pub fn waiting(&self) -> u32 {
        self.groups[self.next..].iter().map(|group| group.n).sum()
    }
}

/// Tuning that modifiers change during a run.
pub struct Mods {
    pub radius: f32,
    pub pull: f32,
    pub slam: f32,
    pub drift: f32,
    pub kill_speed: f32,
    pub core_max: u8,
}

impl Default for Mods {
    fn default() -> Self {
        Self {
            radius: HOLE_RADIUS,
            pull: 1.0,
            slam: 1.0,
            drift: 1.0,
            kill_speed: KILL_SPEED,
            core_max: CORE_HEALTH,
        }
    }
}

pub struct ModDef {
    pub name: &'static str,
    pub desc: &'static str,
    apply: fn(&mut Mods, &mut Health),
}

pub static MODS: [ModDef; 6] = [
    ModDef {
        name: "넓은 인력",
        desc: "인력 반경 +60",
        apply: |mods, _| mods.radius += 60.0,
    },
    ModDef {
        name: "강한 인력",
        desc: "인력 세기 +25%",
        apply: |mods, _| mods.pull *= 1.25,
    },
    ModDef {
        name: "강한 밀쳐내기",
        desc: "밀쳐내기 세기 +40%",
        apply: |mods, _| mods.slam *= 1.4,
    },
    ModDef {
        name: "단단한 코어",
        desc: "코어 체력 +3, 최대치 +3",
        apply: |mods, health| {
            mods.core_max += 3;
            health.0 += 3;
        },
    },
    ModDef {
        name: "느린 표류",
        desc: "파편이 코어에 25% 느리게 도달",
        apply: |mods, _| mods.drift *= 0.75,
    },
    ModDef {
        name: "무른 파편",
        desc: "처치 기준 속도 -30",
        apply: |mods, _| mods.kill_speed = (mods.kill_speed - 30.0).max(90.0),
    },
];

/// What the last fixed steps did that the view should show. The view drains it every frame.
#[derive(Resource, Default)]
pub struct Feedback(pub Vec<FeedbackEvent>);

pub enum FeedbackEvent {
    /// `tag` names what killed when it was not a collision: "벽" or "폭발".
    Kill {
        pos: Vec2,
        score: u32,
        combo: u32,
        tag: &'static str,
    },
    CoreHit {
        amount: u8,
        blast: bool,
    },
    Blast {
        pos: Vec2,
        radius: f32,
    },
    Slam {
        pos: Vec2,
        radius: f32,
    },
}

#[derive(Component)]
pub struct Core;

#[derive(Component)]
pub struct Health(pub u8);

#[derive(Component)]
pub struct Enemy;

/// What an enemy is. Everything that differs between kinds lives in its [`KindDef`].
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Normal,
    Dart,
    Boulder,
    Bomb,
    Shield,
    Repulsor,
}

impl Kind {
    /// In declaration order, so a kind's position here is `kind as usize`.
    pub const ALL: [Kind; 6] = [
        Kind::Normal,
        Kind::Dart,
        Kind::Boulder,
        Kind::Bomb,
        Kind::Shield,
        Kind::Repulsor,
    ];

    pub fn def(self) -> &'static KindDef {
        &KINDS[self as usize]
    }

    /// The kind that first appears in `wave`. Normals are there from the start, so never them.
    pub fn introduced_in(wave: u32) -> Option<Kind> {
        Self::ALL
            .into_iter()
            .find(|kind| *kind != Kind::Normal && kind.def().from_wave == wave)
    }
}

pub struct KindDef {
    pub name: &'static str,
    pub from_wave: u32,
    pub radius: f32,
    /// Divides every acceleration and the slam impulse.
    pub mass: f32,
    pub hp: u8,
    /// Relative chance to make up a group once `from_wave` is reached.
    pub weight: u32,
    /// Multiplies the kill score.
    pub worth: u32,
    /// Multiplies the drift toward the core.
    pub drift: f32,
    /// Speed it enters with, aimed at the core.
    pub launch: f32,
    pub core_damage: u8,
    pub blast: Option<Blast>,
    /// Multiplies the speed a collision needs to hurt either enemy of the pair.
    pub kill_mul: f32,
    pub wall_immune: bool,
    /// Radius within which it pushes other enemies away.
    pub repel: Option<f32>,
    /// Shown at the start of `from_wave`.
    pub hint: &'static str,
}

/// What a bomb does when it dies.
#[derive(Clone, Copy)]
pub struct Blast {
    /// Every enemy within this distance plus its own radius takes one damage.
    pub radius: f32,
    /// The core takes damage when the bomb dies this close to it.
    pub core_radius: f32,
}

const NORMAL: KindDef = KindDef {
    name: "파편",
    from_wave: 1,
    radius: 11.0,
    mass: 1.0,
    hp: 1,
    weight: 10,
    worth: 1,
    drift: 1.0,
    launch: 0.0,
    core_damage: 1,
    blast: None,
    kill_mul: 1.0,
    wall_immune: false,
    repel: None,
    hint: "",
};

/// Indexed by [`Kind`].
static KINDS: [KindDef; 6] = [
    NORMAL,
    KindDef {
        name: "돌진체",
        from_wave: 3,
        radius: 8.0,
        mass: 0.8,
        weight: 4,
        worth: 2,
        drift: 2.5,
        launch: 240.0,
        hint: "주황 돌진체는 곧장 코어로 옵니다. 먼저 잡으세요.",
        ..NORMAL
    },
    KindDef {
        name: "바위",
        from_wave: 5,
        radius: 18.0,
        mass: 6.0,
        hp: 3,
        weight: 2,
        worth: 3,
        core_damage: 3,
        hint: "회색 바위는 거의 안 끌려오고 부딪히는 걸 죽입니다. 모루로 쓰세요. 세 번 맞으면 깨집니다. 코어에 닿으면 -3.",
        ..NORMAL
    },
    KindDef {
        name: "폭탄",
        from_wave: 7,
        radius: 12.0,
        weight: 3,
        worth: 2,
        blast: Some(Blast {
            radius: 90.0,
            core_radius: 130.0,
        }),
        hint: "빨간 폭탄은 죽을 때 주변을 같이 터뜨립니다. 코어 근처에서 터지면 코어 -2.",
        ..NORMAL
    },
    KindDef {
        name: "보호막",
        from_wave: 9,
        radius: 12.0,
        mass: 1.2,
        weight: 3,
        worth: 2,
        kill_mul: 1.6,
        wall_immune: true,
        hint: "파란 보호막은 훨씬 세게 부딪혀야 죽고 벽에는 안 죽습니다.",
        ..NORMAL
    },
    KindDef {
        name: "반발체",
        from_wave: 11,
        weight: 2,
        worth: 2,
        repel: Some(120.0),
        hint: "초록 반발체는 주변 파편을 밀어내 못 뭉치게 합니다. 먼저 치우세요.",
        ..NORMAL
    },
];

#[derive(Component)]
pub struct Velocity(pub Vec2);

/// Run time of the enemy's last slam.
#[derive(Component)]
struct Slammed(f32);

/// Inserted when an enemy's health runs out, or when it touches the core.
#[derive(Component, Clone, Copy)]
enum Doomed {
    /// Carries the other enemy of the pair, so a pair that dies together is reported once.
    Collision(Entity),
    Wall,
    CoreHit,
    Blast,
}

fn start_run(
    mut commands: Commands,
    old: Query<Entity, Or<(With<Enemy>, With<Core>)>>,
    mut hole: ResMut<BlackHole>,
) {
    for entity in &old {
        commands.entity(entity).despawn();
    }
    *hole = BlackHole::default();
    commands.insert_resource(Run {
        elapsed: 0.0,
        score: 0,
        kills: 0,
        wave_kills: 0,
        combo: 1,
        combo_timer: Timer::from_seconds(COMBO_SECS, TimerMode::Once),
        wave: 1,
        plan: WavePlan::new(1, 0.0, &mut rand::rng()),
        clear_timer: 0.0,
        mods: Mods::default(),
        offered: Vec::new(),
    });
    commands.spawn((
        Core,
        Health(CORE_HEALTH),
        Transform::default(),
        DespawnOnExit(Screen::Gameplay),
    ));
}

/// Applies the offered modifier at `index` and starts the next wave.
pub fn choose_mod(
    In(index): In<usize>,
    mut run: ResMut<Run>,
    mut core: Single<&mut Health, With<Core>>,
    mut next_phase: ResMut<NextState<RunPhase>>,
) {
    // Taking the offer turns a second choice in the same frame into a no-op.
    let Some(def) = std::mem::take(&mut run.offered).get(index).copied() else {
        return;
    };
    (def.apply)(&mut run.mods, &mut core);
    run.wave += 1;
    run.wave_kills = 0;
    run.plan = WavePlan::new(run.wave, run.elapsed, &mut rand::rng());
    next_phase.set(RunPhase::Playing);
}

fn tick_run(time: Res<Time<Fixed>>, mut run: ResMut<Run>) {
    run.elapsed += time.delta_secs();
    if run.combo_timer.tick(time.delta()).is_finished() {
        run.combo = 1;
    }
}

fn spawn_wave_groups(
    mut commands: Commands,
    mut run: ResMut<Run>,
    core: Single<&Transform, With<Core>>,
) {
    let mut rng = rand::rng();
    let now = run.elapsed;
    let core_pos = core.translation.xy();
    let plan = &mut run.plan;
    while let Some(group) = plan
        .groups
        .get(plan.next)
        .copied()
        .filter(|group| now - plan.started_at >= group.at)
    {
        let center = group.side.edge_point(&mut rng);
        let launch = group.kind.def().launch;
        for _ in 0..group.n {
            let pos = center
                + vec2(
                    rng.random_range(-GROUP_SPREAD..GROUP_SPREAD),
                    rng.random_range(-GROUP_SPREAD..GROUP_SPREAD),
                );
            let velocity = (core_pos - pos).normalize_or_zero() * launch;
            commands.spawn(enemy(group.kind, pos, velocity));
        }
        plan.next += 1;
        plan.last_spawn_at = now;
    }
}

fn enemy(kind: Kind, pos: Vec2, velocity: Vec2) -> impl Bundle {
    (
        Enemy,
        kind,
        Health(kind.def().hp),
        Velocity(velocity),
        Transform::from_translation(pos.extend(0.0)),
        DespawnOnExit(Screen::Gameplay),
    )
}

fn apply_slam(
    mut commands: Commands,
    mut hole: ResMut<BlackHole>,
    run: Res<Run>,
    mut feedback: ResMut<Feedback>,
    mut enemies: Query<(Entity, &Kind, &Transform, &mut Velocity), With<Enemy>>,
) {
    let Some(strength) = hole.slam.take() else {
        return;
    };
    let radius = run.mods.radius;
    for (entity, kind, transform, mut velocity) in &mut enemies {
        let away = transform.translation.xy() - hole.pos;
        let dist = away.length();
        if dist < radius {
            let impulse = SLAM_IMPULSE * run.mods.slam * strength * (1.0 - dist / radius * 0.5)
                / kind.def().mass;
            velocity.0 += away.normalize_or_zero() * impulse;
            commands.entity(entity).insert(Slammed(run.elapsed));
        }
    }
    feedback.0.push(FeedbackEvent::Slam {
        pos: hole.pos,
        radius,
    });
}

fn apply_forces(
    time: Res<Time<Fixed>>,
    hole: Res<BlackHole>,
    run: Res<Run>,
    core: Single<&Transform, With<Core>>,
    mut enemies: Query<(&Kind, &Transform, &mut Velocity), With<Enemy>>,
) {
    let dt = time.delta_secs();
    let core_pos = core.translation.xy();
    let mods = &run.mods;
    // Once a wave has fully spawned and lingers, the rest rush in so a wave cannot stall.
    let rush = if run.plan.exhausted() && run.elapsed - run.plan.last_spawn_at > RUSH_AFTER_SECS {
        RUSH_FACTOR
    } else {
        1.0
    };
    let repulsors: Vec<(Vec2, f32)> = enemies
        .iter()
        .filter_map(|(kind, transform, _)| {
            kind.def()
                .repel
                .map(|radius| (transform.translation.xy(), radius))
        })
        .collect();
    for (kind, transform, mut velocity) in &mut enemies {
        let def = kind.def();
        let pos = transform.translation.xy();
        let mut accel =
            (core_pos - pos).normalize_or_zero() * DRIFT_ACCEL * mods.drift * rush * def.drift;
        let grabbed = hole.grabs(pos, mods.radius);
        if grabbed {
            let to_hole = hole.pos - pos;
            accel += to_hole.normalize_or_zero() * HOLE_PULL * mods.pull
                / (to_hole.length() + HOLE_SOFTENING);
        }
        // A repulsor is at zero distance from itself, which pushes it nowhere.
        for &(source, radius) in &repulsors {
            let away = pos - source;
            let dist = away.length();
            if dist < radius {
                accel += away.normalize_or_zero() * REPEL_ACCEL / (dist + REPEL_SOFTENING);
            }
        }
        let drag = if grabbed { DRAG_HELD } else { DRAG_RELEASED };
        let v = velocity.0 + accel / def.mass * dt;
        velocity.0 = (v - v * drag * dt).clamp_length_max(MAX_SPEED);
    }
}

fn integrate(time: Res<Time<Fixed>>, mut bodies: Query<(&mut Transform, &Velocity)>) {
    for (mut transform, velocity) in &mut bodies {
        transform.translation += (velocity.0 * time.delta_secs()).extend(0.0);
    }
}

fn bounce_walls(
    mut commands: Commands,
    run: Res<Run>,
    mut enemies: Query<
        (
            Entity,
            &Kind,
            &mut Health,
            &mut Transform,
            &mut Velocity,
            Option<&Slammed>,
        ),
        With<Enemy>,
    >,
) {
    let bound = ARENA / 2.0 + WALL_MARGIN;
    for (entity, kind, mut health, mut transform, mut velocity, slammed) in &mut enemies {
        let pos = transform.translation.xy();
        let beyond = pos.abs().cmpgt(bound);
        if !beyond.any() {
            continue;
        }
        let into = Vec2::select(beyond, velocity.0 * pos.signum(), Vec2::ZERO).max_element();
        // Only a thrown enemy is hurt by the wall; pulling one into the edge is not a hit.
        let thrown = slammed.is_some_and(|slammed| run.elapsed - slammed.0 < SLAM_KILL_SECS);
        if into > run.mods.kill_speed && thrown && !kind.def().wall_immune {
            hit(&mut commands, entity, &mut health, Doomed::Wall);
        }
        let inward = -pos.signum() * velocity.0.abs() * WALL_BOUNCE;
        velocity.0 = Vec2::select(beyond, inward, velocity.0);
        transform.translation = pos.clamp(-bound, bound).extend(transform.translation.z);
    }
}

/// Takes one health from an enemy and dooms it once none is left.
fn hit(commands: &mut Commands, entity: Entity, health: &mut Health, doom: Doomed) {
    health.0 = health.0.saturating_sub(1);
    if health.0 == 0 {
        commands.entity(entity).insert(doom);
    }
}

fn collide_enemies(
    mut commands: Commands,
    run: Res<Run>,
    mut enemies: Query<
        (Entity, &Kind, &mut Health, &mut Transform, &Velocity),
        (With<Enemy>, Without<Doomed>),
    >,
) {
    let mut bodies: Vec<_> = enemies.iter_mut().collect();
    for i in 0..bodies.len() {
        for j in i + 1..bodies.len() {
            let [
                (a, a_kind, a_health, a_transform, a_velocity),
                (b, b_kind, b_health, b_transform, b_velocity),
            ] = bodies.get_disjoint_mut([i, j]).expect("i < j");
            let (a_def, b_def) = (a_kind.def(), b_kind.def());
            let offset = a_transform.translation.xy() - b_transform.translation.xy();
            let dist = offset.length();
            let contact = a_def.radius + b_def.radius;
            if a_health.0 == 0 || b_health.0 == 0 || dist >= contact {
                continue;
            }
            let kill_speed = run.mods.kill_speed * a_def.kill_mul.max(b_def.kill_mul);
            if (a_velocity.0 - b_velocity.0).length() > kill_speed {
                hit(&mut commands, *a, a_health, Doomed::Collision(*b));
                hit(&mut commands, *b, b_health, Doomed::Collision(*a));
            } else {
                let push = offset.normalize_or_zero() * (contact - dist);
                let a_share = b_def.mass / (a_def.mass + b_def.mass);
                a_transform.translation += (push * a_share).extend(0.0);
                b_transform.translation -= (push * (1.0 - a_share)).extend(0.0);
            }
        }
    }
}

fn collide_core(
    mut commands: Commands,
    core: Single<&Transform, With<Core>>,
    enemies: Query<(Entity, &Kind, &Transform), (With<Enemy>, Without<Doomed>)>,
) {
    let core_pos = core.translation.xy();
    for (entity, kind, transform) in &enemies {
        if transform.translation.xy().distance(core_pos) < CORE_RADIUS + kind.def().radius {
            commands.entity(entity).insert(Doomed::CoreHit);
        }
    }
}

fn resolve_deaths(
    mut commands: Commands,
    doomed: Query<(Entity, &Doomed, &Kind, &Transform)>,
    mut alive: Query<(Entity, &Kind, &Transform, &mut Health), (With<Enemy>, Without<Doomed>)>,
    core: Single<(&mut Health, &Transform), (With<Core>, Without<Enemy>)>,
    mut run: ResMut<Run>,
    mut feedback: ResMut<Feedback>,
) {
    let (mut core_health, core_transform) = core.into_inner();
    let core_pos = core_transform.translation.xy();
    // The partner, when both enemies died in the same hit. The earlier entity reports the pair.
    let pair = |entity: Entity, partner: Entity| {
        doomed
            .get(partner)
            .ok()
            .filter(|(_, doom, ..)| matches!(doom, Doomed::Collision(back) if *back == entity))
    };
    let mut deaths: Vec<_> = doomed
        .iter()
        .map(|(entity, doom, kind, transform)| (entity, *doom, *kind, transform.translation.xy()))
        .collect();
    // Collision and wall kills grow the combo before any of this step's kills is scored.
    let events = deaths
        .iter()
        .filter(|&&(entity, doom, ..)| match doom {
            Doomed::Collision(partner) => entity < partner || pair(entity, partner).is_none(),
            Doomed::Wall => true,
            Doomed::CoreHit | Doomed::Blast => false,
        })
        .count();
    if events > 0 {
        run.combo += events as u32;
        run.combo_timer.reset();
    }
    let mut next = 0;
    while let Some(&(entity, doom, kind, pos)) = deaths.get(next) {
        next += 1;
        commands.entity(entity).despawn();
        let def = kind.def();
        match doom {
            Doomed::Collision(partner) => match pair(entity, partner) {
                Some((_, _, partner_kind, partner_transform)) => {
                    if entity < partner {
                        let mid = (pos + partner_transform.translation.xy()) / 2.0;
                        let worth = def.worth + partner_kind.def().worth;
                        credit(&mut run, &mut feedback, mid, 2, worth, "");
                    }
                }
                None => credit(&mut run, &mut feedback, pos, 1, def.worth, ""),
            },
            Doomed::Wall => credit(&mut run, &mut feedback, pos, 1, def.worth, "벽"),
            Doomed::Blast => credit(&mut run, &mut feedback, pos, 1, def.worth, "폭발"),
            Doomed::CoreHit => {
                core_health.0 = core_health.0.saturating_sub(def.core_damage);
                feedback.0.push(FeedbackEvent::CoreHit {
                    amount: def.core_damage,
                    blast: false,
                });
            }
        }
        let Some(blast) = def.blast else {
            continue;
        };
        feedback.0.push(FeedbackEvent::Blast {
            pos,
            radius: blast.radius,
        });
        for (victim, victim_kind, transform, mut health) in &mut alive {
            let at = transform.translation.xy();
            if health.0 == 0 || at.distance(pos) >= blast.radius + victim_kind.def().radius {
                continue;
            }
            health.0 -= 1;
            run.combo += 1;
            run.combo_timer.reset();
            if health.0 == 0 {
                deaths.push((victim, Doomed::Blast, *victim_kind, at));
            }
        }
        if pos.distance(core_pos) < blast.core_radius {
            core_health.0 = core_health.0.saturating_sub(BLAST_CORE_DAMAGE);
            feedback.0.push(FeedbackEvent::CoreHit {
                amount: BLAST_CORE_DAMAGE,
                blast: true,
            });
        }
    }
}

/// Scores one kill event at the current combo.
fn credit(
    run: &mut Run,
    feedback: &mut Feedback,
    pos: Vec2,
    killed: u32,
    worth: u32,
    tag: &'static str,
) {
    let score = KILL_SCORE * run.combo * worth;
    run.kills += killed;
    run.wave_kills += killed;
    run.score += score;
    feedback.0.push(FeedbackEvent::Kill {
        pos: pos.clamp(-ARENA / 2.0, ARENA / 2.0),
        score,
        combo: run.combo,
        tag,
    });
}

fn advance_phase(
    time: Res<Time<Fixed>>,
    mut core: Single<&mut Health, With<Core>>,
    enemies: Query<(), With<Enemy>>,
    mut run: ResMut<Run>,
    mut next_phase: ResMut<NextState<RunPhase>>,
) {
    if core.0 == 0 {
        next_phase.set(RunPhase::Over);
        return;
    }
    // A wave clears with at most one straggler left, which carries into the next wave.
    if !run.plan.exhausted() || enemies.iter().count() > 1 {
        run.clear_timer = 0.0;
        return;
    }
    run.clear_timer += time.delta_secs();
    if run.clear_timer > CLEAR_SECS {
        // Another fixed step can run before the phase changes, so clear only once.
        run.clear_timer = 0.0;
        if run.clear_heals() {
            core.0 = (core.0 + 1).min(run.mods.core_max);
        }
        run.offered = MODS
            .choose_multiple(&mut rand::rng(), OFFERED_MODS)
            .collect();
        next_phase.set(RunPhase::Pick);
    }
}

#[cfg(test)]
mod tests {
    use bevy::state::app::StatesPlugin;

    use super::*;

    fn gameplay_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin));
        app.init_state::<Screen>();
        app.add_plugins(plugin);
        app.update();
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Gameplay);
        app.world_mut().run_schedule(StateTransition);
        app
    }

    /// Steps the fixed schedule for up to `secs`, calling `after_step` after each step
    /// and stopping early once it returns true. Returns whether it did.
    fn simulate(app: &mut App, secs: f32, mut after_step: impl FnMut(&mut World) -> bool) -> bool {
        let world = app.world_mut();
        let timestep = world.resource::<Time<Fixed>>().timestep();
        for _ in 0..(secs / timestep.as_secs_f32()) as u32 {
            world.resource_mut::<Time<Fixed>>().advance_by(timestep);
            world.run_schedule(FixedUpdate);
            world.run_schedule(StateTransition);
            if after_step(world) {
                return true;
            }
        }
        false
    }

    fn enemies(world: &mut World) -> Vec<(Entity, Vec2)> {
        world
            .query_filtered::<(Entity, &Transform), With<Enemy>>()
            .iter(world)
            .map(|(entity, transform)| (entity, transform.translation.xy()))
            .collect()
    }

    fn phase(world: &World) -> RunPhase {
        *world.resource::<State<RunPhase>>().get()
    }

    #[test]
    fn holding_between_two_groups_makes_them_kill_each_other() {
        let mut app = gameplay_app();
        simulate(&mut app, 5.0, |_| false);
        let world = app.world_mut();
        let positions: Vec<Vec2> = enemies(world).into_iter().map(|(_, pos)| pos).collect();
        // Both wave 1 groups have two enemies, so their midpoint is the mean of all of them.
        let midpoint = positions.iter().sum::<Vec2>() / positions.len() as f32;
        *world.resource_mut::<BlackHole>() = BlackHole {
            pos: midpoint,
            active: true,
            ..default()
        };
        simulate(&mut app, 15.0, |_| false);

        assert!(app.world().resource::<Run>().kills > 0);
    }

    #[test]
    fn unattended_run_clears_waves_then_ends() {
        let mut app = gameplay_app();
        let ended = simulate(&mut app, 150.0, |world| {
            if phase(world) == RunPhase::Pick {
                world.run_system_cached_with(choose_mod, 0).unwrap();
            }
            phase(world) == RunPhase::Over
        });

        assert!(ended);
        assert!(app.world().resource::<Run>().wave >= 2);
    }

    #[test]
    fn slammed_straggler_dies_on_the_wall() {
        let mut app = gameplay_app();
        simulate(&mut app, 2.0, |world| !enemies(world).is_empty());
        let world = app.world_mut();
        let found = enemies(world);
        let (straggler, _) = found[0];
        for &(entity, _) in &found[1..] {
            world.despawn(entity);
        }
        world
            .entity_mut(straggler)
            .insert((Transform::from_xyz(350.0, 0.0, 0.0), Velocity(Vec2::ZERO)));
        // Hold between the straggler and the right wall so it flies through the hole toward the wall.
        *world.resource_mut::<BlackHole>() = BlackHole {
            pos: vec2(520.0, 0.0),
            active: true,
            ..default()
        };
        simulate(&mut app, 1.0, |_| false);
        let world = app.world_mut();
        let mut hole = world.resource_mut::<BlackHole>();
        hole.active = false;
        hole.slam = Some(1.0);
        let gone = simulate(&mut app, 2.0, |world| world.get_entity(straggler).is_err());

        let world = app.world_mut();
        assert!(gone);
        assert!(enemies(world).is_empty());
        assert_eq!(world.resource::<Run>().kills, 1);
    }

    #[test]
    fn waves_bring_in_kinds_on_schedule() {
        let mut rng = rand::rng();
        let mut seen = Vec::new();
        for wave in 1..=14 {
            for _ in 0..50 {
                let plan = WavePlan::new(wave, 0.0, &mut rng);
                assert_eq!(plan.waiting(), 4 + 3 * (wave - 1));
                for group in &plan.groups {
                    let def = group.kind.def();
                    assert!(def.from_wave <= wave, "{} in wave {wave}", def.name);
                    assert!(wave > 1 || group.kind == Kind::Normal);
                    if !seen.contains(&group.kind) {
                        seen.push(group.kind);
                    }
                }
            }
        }
        assert_eq!(seen.len(), Kind::ALL.len());
    }

    #[test]
    fn dying_bomb_takes_its_neighbors_along() {
        let mut app = gameplay_app();
        let world = app.world_mut();
        let bomb = world
            .spawn(enemy(Kind::Bomb, vec2(300.0, 0.0), Vec2::ZERO))
            .id();
        let neighbors = [vec2(250.0, 0.0), vec2(350.0, 0.0)]
            .map(|pos| world.spawn(enemy(Kind::Normal, pos, Vec2::ZERO)).id());
        world.entity_mut(bomb).insert(Doomed::Blast);
        simulate(&mut app, 1.0, |_| true);

        let world = app.world_mut();
        assert!(neighbors.iter().all(|&n| world.get_entity(n).is_err()));
        // The bomb and both neighbors.
        assert_eq!(world.resource::<Run>().kills, 3);
        let core = world
            .query_filtered::<&Health, With<Core>>()
            .single(world)
            .unwrap();
        assert_eq!(core.0, CORE_HEALTH);
    }

    #[test]
    fn boulder_survives_the_hit_that_kills_a_normal() {
        let mut app = gameplay_app();
        let world = app.world_mut();
        let boulder = world
            .spawn(enemy(Kind::Boulder, vec2(300.0, 0.0), Vec2::ZERO))
            .id();
        let normal = world
            .spawn(enemy(Kind::Normal, vec2(275.0, 0.0), vec2(400.0, 0.0)))
            .id();
        simulate(&mut app, 1.0, |_| true);

        let world = app.world();
        assert!(world.get_entity(normal).is_err());
        assert_eq!(world.get::<Health>(boulder).map(|health| health.0), Some(2));
    }
}
