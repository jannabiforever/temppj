//! The rules of a run. Nothing here knows how the run is drawn.

use bevy::prelude::*;
use rand::Rng;

use crate::{PausableSystems, screens::Screen};

pub const ARENA: Vec2 = vec2(1280.0, 720.0);
pub const CORE_RADIUS: f32 = 22.0;
pub const ENEMY_RADIUS: f32 = 11.0;
const CORE_HEALTH: u8 = 10;
const SPAWN_MARGIN: f32 = 24.0;
const BASE_SPAWN_RATE: f32 = 1.4;
const SPAWN_RATE_GROWTH: f32 = 0.09;
const DRIFT_ACCEL: f32 = 70.0;
const HOLE_PULL: f32 = 90000.0;
const HOLE_SOFTENING: f32 = 60.0;
const DRAG_HELD: f32 = 0.25;
const DRAG_RELEASED: f32 = 0.9;
const MAX_SPEED: f32 = 900.0;
const KILL_SPEED: f32 = 170.0;
const COMBO_SECS: f32 = 0.7;
const KILL_SCORE: u32 = 10;

pub(super) fn plugin(app: &mut App) {
    app.add_sub_state::<RunPhase>();
    app.init_resource::<BlackHole>();
    app.add_systems(OnEnter(RunPhase::Playing), start_run);
    app.add_systems(
        FixedUpdate,
        (
            tick_run,
            spawn_enemies,
            apply_forces,
            integrate,
            collide_enemies,
            collide_core,
            resolve_deaths,
            end_run_when_core_dead,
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
    Over,
}

/// Where the player holds the black hole, in world space.
#[derive(Resource, Default)]
pub struct BlackHole {
    pub pos: Vec2,
    pub active: bool,
}

#[derive(Resource)]
pub struct Run {
    pub elapsed: f32,
    pub score: u32,
    pub kills: u32,
    pub combo: u32,
    combo_timer: Timer,
    spawn_debt: f32,
}

#[derive(Component)]
pub struct Core;

#[derive(Component)]
pub struct Health(pub u8);

#[derive(Component)]
pub struct Enemy;

#[derive(Component)]
pub struct Velocity(Vec2);

#[derive(Component)]
enum Doomed {
    Collision,
    CoreHit,
}

fn start_run(mut commands: Commands) {
    commands.insert_resource(Run {
        elapsed: 0.0,
        score: 0,
        kills: 0,
        combo: 1,
        combo_timer: Timer::from_seconds(COMBO_SECS, TimerMode::Once),
        spawn_debt: 0.0,
    });
    commands.spawn((
        Core,
        Health(CORE_HEALTH),
        Transform::default(),
        DespawnOnExit(RunPhase::Playing),
    ));
}

fn tick_run(time: Res<Time<Fixed>>, mut run: ResMut<Run>) {
    let whole_secs = run.elapsed as u32;
    run.elapsed += time.delta_secs();
    run.score += run.elapsed as u32 - whole_secs;
    if run.combo_timer.tick(time.delta()).is_finished() {
        run.combo = 1;
    }
}

fn spawn_enemies(mut commands: Commands, time: Res<Time<Fixed>>, mut run: ResMut<Run>) {
    run.spawn_debt += time.delta_secs() * (BASE_SPAWN_RATE + SPAWN_RATE_GROWTH * run.elapsed);
    let mut rng = rand::rng();
    while run.spawn_debt >= 1.0 {
        run.spawn_debt -= 1.0;
        spawn_enemy(&mut commands, edge_point(&mut rng));
    }
}

fn spawn_enemy(commands: &mut Commands, pos: Vec2) {
    commands.spawn((
        Enemy,
        Velocity(Vec2::ZERO),
        Transform::from_translation(pos.extend(0.0)),
        DespawnOnExit(RunPhase::Playing),
    ));
}

fn edge_point(rng: &mut impl Rng) -> Vec2 {
    let half = ARENA / 2.0;
    let out = half + SPAWN_MARGIN;
    let x = rng.random_range(-half.x..half.x);
    let y = rng.random_range(-half.y..half.y);
    match rng.random_range(0..4) {
        0 => vec2(x, out.y),
        1 => vec2(x, -out.y),
        2 => vec2(out.x, y),
        _ => vec2(-out.x, y),
    }
}

fn apply_forces(
    time: Res<Time<Fixed>>,
    hole: Res<BlackHole>,
    core: Single<&Transform, With<Core>>,
    mut enemies: Query<(&Transform, &mut Velocity), With<Enemy>>,
) {
    let dt = time.delta_secs();
    let core_pos = core.translation.xy();
    let drag = if hole.active {
        DRAG_HELD
    } else {
        DRAG_RELEASED
    };
    for (transform, mut velocity) in &mut enemies {
        let pos = transform.translation.xy();
        let mut accel = (core_pos - pos).normalize_or_zero() * DRIFT_ACCEL;
        if hole.active {
            let to_hole = hole.pos - pos;
            accel += to_hole.normalize_or_zero() * HOLE_PULL / (to_hole.length() + HOLE_SOFTENING);
        }
        let v = velocity.0 + accel * dt;
        velocity.0 = (v - v * drag * dt).clamp_length_max(MAX_SPEED);
    }
}

fn integrate(time: Res<Time<Fixed>>, mut bodies: Query<(&mut Transform, &Velocity)>) {
    for (mut transform, velocity) in &mut bodies {
        transform.translation += (velocity.0 * time.delta_secs()).extend(0.0);
    }
}

fn collide_enemies(
    mut commands: Commands,
    mut enemies: Query<(Entity, &mut Transform, &Velocity), With<Enemy>>,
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
            if (bodies[i].2.0 - bodies[j].2.0).length() > KILL_SPEED {
                dead[i] = true;
                dead[j] = true;
            } else {
                let push = (offset.normalize_or_zero() * (contact - dist) / 2.0).extend(0.0);
                bodies[i].1.translation += push;
                bodies[j].1.translation -= push;
            }
        }
    }
    for ((entity, ..), dead) in bodies.iter().zip(dead) {
        if dead {
            commands.entity(*entity).insert(Doomed::Collision);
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
    doomed: Query<(Entity, &Doomed)>,
    mut core: Single<&mut Health, With<Core>>,
    mut run: ResMut<Run>,
) {
    let mut killed = 0;
    for (entity, doom) in &doomed {
        commands.entity(entity).despawn();
        match doom {
            Doomed::Collision => killed += 1,
            Doomed::CoreHit => core.0 = core.0.saturating_sub(1),
        }
    }
    if killed > 0 {
        // Every pair grows the combo before any of this step's kills is scored.
        run.combo += killed / 2;
        run.combo_timer.reset();
        run.kills += killed;
        run.score += KILL_SCORE * run.combo * killed;
    }
}

fn end_run_when_core_dead(
    core: Single<&Health, With<Core>>,
    mut next_phase: ResMut<NextState<RunPhase>>,
) {
    if core.0 == 0 {
        next_phase.set(RunPhase::Over);
    }
}

#[cfg(test)]
mod tests {
    use bevy::state::app::StatesPlugin;

    use super::*;

    #[derive(Resource, Default)]
    struct Spawned(u32);

    fn gameplay_app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, StatesPlugin));
        app.init_state::<Screen>();
        app.add_plugins(plugin);
        app.init_resource::<Spawned>();
        app.add_observer(|_: On<Add<Enemy>>, mut spawned: ResMut<Spawned>| spawned.0 += 1);
        app.update();
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Gameplay);
        app.world_mut().run_schedule(StateTransition);
        app
    }

    /// Steps the fixed schedule for `secs` and returns the lowest core health seen.
    fn simulate(app: &mut App, secs: f32) -> u8 {
        let world = app.world_mut();
        let timestep = world.resource::<Time<Fixed>>().timestep();
        let mut lowest = u8::MAX;
        for _ in 0..(secs / timestep.as_secs_f32()) as u32 {
            world.resource_mut::<Time<Fixed>>().advance_by(timestep);
            world.run_schedule(FixedUpdate);
            if let Ok(health) = world.query_filtered::<&Health, With<Core>>().single(world) {
                lowest = lowest.min(health.0);
            }
            world.run_schedule(StateTransition);
        }
        lowest
    }

    #[test]
    fn held_hole_makes_enemies_kill_each_other() {
        let mut app = gameplay_app();
        *app.world_mut().resource_mut::<BlackHole>() = BlackHole {
            pos: vec2(300.0, 0.0),
            active: true,
        };
        simulate(&mut app, 20.0);

        let world = app.world_mut();
        let alive = world
            .query_filtered::<(), With<Enemy>>()
            .iter(world)
            .count() as u32;
        assert!(world.resource::<Run>().kills > 0);
        assert!(alive < world.resource::<Spawned>().0);
    }

    #[test]
    fn unattended_core_falls_and_ends_the_run() {
        let mut app = gameplay_app();
        let lowest_health = simulate(&mut app, 90.0);

        assert_eq!(lowest_health, 0);
        assert_eq!(
            *app.world().resource::<State<RunPhase>>().get(),
            RunPhase::Over
        );
    }
}
