//! The rules of a run. Nothing here knows how the run is drawn.

use std::ops::Range;

use bevy::prelude::*;
use rand::{Rng, seq::IndexedRandom};

use crate::{PausableSystems, screens::Screen};

pub const ARENA: Vec2 = vec2(1280.0, 720.0);
pub const CORE_RADIUS: f32 = 22.0;
pub const ENEMY_RADIUS: f32 = 11.0;
const CORE_HEALTH: u8 = 10;
const SPAWN_MARGIN: f32 = 24.0;
const SPAWN_INSET: f32 = 80.0;
const GROUP_SPREAD: f32 = 34.0;
const FIRST_GROUP_SECS: f32 = 1.0;
const GROUP_GAP_SECS: Range<f32> = 2.2..3.8;
const OPPOSITE_SIDE_CHANCE: f64 = 0.7;
const RUSH_AFTER_SECS: f32 = 20.0;
const RUSH_FACTOR: f32 = 3.0;
const WALL_MARGIN: f32 = 12.0;
const WALL_BOUNCE: f32 = 0.3;
const DRIFT_ACCEL: f32 = 70.0;
const HOLE_RADIUS: f32 = 240.0;
const HOLE_PULL: f32 = 90000.0;
const HOLE_SOFTENING: f32 = 60.0;
const DRAG_HELD: f32 = 0.25;
const DRAG_RELEASED: f32 = 0.9;
const MAX_SPEED: f32 = 900.0;
const KILL_SPEED: f32 = 170.0;
const SLAM_IMPULSE: f32 = 520.0;
const SLAM_FULL_SECS: f32 = 0.8;
const SLAM_MIN_STRENGTH: f32 = 0.35;
const SLAM_KILL_SECS: f32 = 0.8;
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

/// When and where each group of the current wave enters.
pub struct WavePlan {
    groups: Vec<Group>,
    next: usize,
    started_at: f32,
    last_spawn_at: f32,
}

#[derive(Clone, Copy)]
struct Group {
    at: f32,
    n: u32,
    side: Side,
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
            groups.push(Group { at, n, side });
            left -= n;
            // Wave 1 turns to the adjacent side so "between the groups" is a corner, not the core.
            let opposite = wave > 1 && rng.random_bool(OPPOSITE_SIDE_CHANCE);
            side = side.turned(if opposite { 2 } else { 1 });
            at += rng.random_range(GROUP_GAP_SECS);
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
        name: "Wider pull",
        desc: "Pull radius +60",
        apply: |mods, _| mods.radius += 60.0,
    },
    ModDef {
        name: "Stronger pull",
        desc: "Pull force +25%",
        apply: |mods, _| mods.pull *= 1.25,
    },
    ModDef {
        name: "Bigger slam",
        desc: "Slam force +40%",
        apply: |mods, _| mods.slam *= 1.4,
    },
    ModDef {
        name: "Hardened core",
        desc: "Core health +3, max +3",
        apply: |mods, health| {
            mods.core_max += 3;
            health.0 += 3;
        },
    },
    ModDef {
        name: "Slow drift",
        desc: "Enemies reach the core 25% slower",
        apply: |mods, _| mods.drift *= 0.75,
    },
    ModDef {
        name: "Brittle enemies",
        desc: "Kill speed -30",
        apply: |mods, _| mods.kill_speed = (mods.kill_speed - 30.0).max(90.0),
    },
];

/// What the last fixed steps did that the view should show. The view drains it every frame.
#[derive(Resource, Default)]
pub struct Feedback(pub Vec<FeedbackEvent>);

pub enum FeedbackEvent {
    Kill { pos: Vec2, score: u32, combo: u32 },
    CoreHit,
    Slam { pos: Vec2, radius: f32 },
}

#[derive(Component)]
pub struct Core;

#[derive(Component)]
pub struct Health(pub u8);

#[derive(Component)]
pub struct Enemy;

#[derive(Component)]
pub struct Velocity(pub Vec2);

/// Run time of the enemy's last slam.
#[derive(Component)]
struct Slammed(f32);

#[derive(Component)]
enum Doomed {
    /// Carries the other enemy of the pair, so the pair is reported once.
    Collision(Entity),
    Wall,
    CoreHit,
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

fn spawn_wave_groups(mut commands: Commands, mut run: ResMut<Run>) {
    let mut rng = rand::rng();
    let now = run.elapsed;
    let plan = &mut run.plan;
    while let Some(group) = plan
        .groups
        .get(plan.next)
        .copied()
        .filter(|group| now - plan.started_at >= group.at)
    {
        let center = group.side.edge_point(&mut rng);
        for _ in 0..group.n {
            let offset = vec2(
                rng.random_range(-GROUP_SPREAD..GROUP_SPREAD),
                rng.random_range(-GROUP_SPREAD..GROUP_SPREAD),
            );
            commands.spawn((
                Enemy,
                Velocity(Vec2::ZERO),
                Transform::from_translation((center + offset).extend(0.0)),
                DespawnOnExit(Screen::Gameplay),
            ));
        }
        plan.next += 1;
        plan.last_spawn_at = now;
    }
}

fn apply_slam(
    mut commands: Commands,
    mut hole: ResMut<BlackHole>,
    run: Res<Run>,
    mut feedback: ResMut<Feedback>,
    mut enemies: Query<(Entity, &Transform, &mut Velocity), With<Enemy>>,
) {
    let Some(strength) = hole.slam.take() else {
        return;
    };
    let radius = run.mods.radius;
    for (entity, transform, mut velocity) in &mut enemies {
        let away = transform.translation.xy() - hole.pos;
        let dist = away.length();
        if dist < radius {
            let impulse = SLAM_IMPULSE * run.mods.slam * strength * (1.0 - dist / radius * 0.5);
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
    mut enemies: Query<(&Transform, &mut Velocity), With<Enemy>>,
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
    for (transform, mut velocity) in &mut enemies {
        let pos = transform.translation.xy();
        let mut accel = (core_pos - pos).normalize_or_zero() * DRIFT_ACCEL * mods.drift * rush;
        let grabbed = hole.grabs(pos, mods.radius);
        if grabbed {
            let to_hole = hole.pos - pos;
            accel += to_hole.normalize_or_zero() * HOLE_PULL * mods.pull
                / (to_hole.length() + HOLE_SOFTENING);
        }
        let drag = if grabbed { DRAG_HELD } else { DRAG_RELEASED };
        let v = velocity.0 + accel * dt;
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
    mut enemies: Query<(Entity, &mut Transform, &mut Velocity, Option<&Slammed>), With<Enemy>>,
) {
    let bound = ARENA / 2.0 + WALL_MARGIN;
    for (entity, mut transform, mut velocity, slammed) in &mut enemies {
        let pos = transform.translation.xy();
        let beyond = pos.abs().cmpgt(bound);
        if !beyond.any() {
            continue;
        }
        let into = Vec2::select(beyond, velocity.0 * pos.signum(), Vec2::ZERO).max_element();
        // Only a thrown enemy dies on the wall; pulling one into the edge is not a kill.
        let thrown = slammed.is_some_and(|slammed| run.elapsed - slammed.0 < SLAM_KILL_SECS);
        if into > run.mods.kill_speed && thrown {
            commands.entity(entity).insert(Doomed::Wall);
        } else {
            let inward = -pos.signum() * velocity.0.abs() * WALL_BOUNCE;
            velocity.0 = Vec2::select(beyond, inward, velocity.0);
            transform.translation = pos.clamp(-bound, bound).extend(transform.translation.z);
        }
    }
}

fn collide_enemies(
    mut commands: Commands,
    run: Res<Run>,
    mut enemies: Query<(Entity, &mut Transform, &Velocity), (With<Enemy>, Without<Doomed>)>,
) {
    let contact = 2.0 * ENEMY_RADIUS;
    let mut bodies: Vec<_> = enemies.iter_mut().collect();
    let mut dead = vec![false; bodies.len()];
    for i in 0..bodies.len() {
        for j in i + 1..bodies.len() {
            if dead[i] || dead[j] {
                continue;
            }
            let offset = bodies[i].1.translation.xy() - bodies[j].1.translation.xy();
            let dist = offset.length();
            if dist >= contact {
                continue;
            }
            if (bodies[i].2.0 - bodies[j].2.0).length() > run.mods.kill_speed {
                dead[i] = true;
                dead[j] = true;
                commands
                    .entity(bodies[i].0)
                    .insert(Doomed::Collision(bodies[j].0));
                commands
                    .entity(bodies[j].0)
                    .insert(Doomed::Collision(bodies[i].0));
            } else {
                let push = (offset.normalize_or_zero() * (contact - dist) / 2.0).extend(0.0);
                bodies[i].1.translation += push;
                bodies[j].1.translation -= push;
            }
        }
    }
}

fn collide_core(
    mut commands: Commands,
    core: Single<&Transform, With<Core>>,
    enemies: Query<(Entity, &Transform), (With<Enemy>, Without<Doomed>)>,
) {
    let core_pos = core.translation.xy();
    for (entity, transform) in &enemies {
        if transform.translation.xy().distance(core_pos) < CORE_RADIUS + ENEMY_RADIUS {
            commands.entity(entity).insert(Doomed::CoreHit);
        }
    }
}

fn resolve_deaths(
    mut commands: Commands,
    doomed: Query<(Entity, &Doomed, &Transform)>,
    mut core: Single<&mut Health, With<Core>>,
    mut run: ResMut<Run>,
    mut feedback: ResMut<Feedback>,
) {
    // Each kill event: where it happened and how many enemies it killed.
    let mut kills = Vec::new();
    for (entity, doom, transform) in &doomed {
        commands.entity(entity).despawn();
        let pos = transform.translation.xy();
        match *doom {
            Doomed::Collision(partner) if entity < partner => {
                let partner_pos = doomed
                    .get(partner)
                    .map_or(pos, |(.., transform)| transform.translation.xy());
                kills.push(((pos + partner_pos) / 2.0, 2));
            }
            Doomed::Collision(_) => {}
            Doomed::Wall => kills.push((pos, 1)),
            Doomed::CoreHit => {
                core.0 = core.0.saturating_sub(1);
                feedback.0.push(FeedbackEvent::CoreHit);
            }
        }
    }
    if kills.is_empty() {
        return;
    }
    // Every kill event grows the combo before any of this step's kills is scored.
    run.combo += kills.len() as u32;
    run.combo_timer.reset();
    for (pos, killed) in kills {
        let score = KILL_SCORE * run.combo * killed;
        run.kills += killed;
        run.wave_kills += killed;
        run.score += score;
        feedback.0.push(FeedbackEvent::Kill {
            pos: pos.clamp(-ARENA / 2.0, ARENA / 2.0),
            score,
            combo: run.combo,
        });
    }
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
        core.0 = (core.0 + 1).min(run.mods.core_max);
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
}
