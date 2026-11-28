//! How a run looks and how the mouse drives it.

use bevy::{prelude::*, window::PrimaryWindow};

use crate::{
    AppSystems, PausableSystems,
    asset_tracking::LoadResource,
    audio::music,
    game::sim::{
        BlackHole, CORE_RADIUS, Core, ENEMY_RADIUS, Enemy, Feedback, FeedbackEvent, Health, Run,
        RunPhase, Velocity, choose_mod,
    },
    screens::Screen,
    theme::{
        palette::{CORE_FILL, CORE_HIT, ENEMY_FAST, ENEMY_FILL, HOLE_RING},
        widget,
    },
};

const HOLE_RING_RADIUS: f32 = 10.0;
const HOLE_RING_GROWTH: f32 = 8.0;
const HOLE_RING_MAX_GROWTH: f32 = 6.0;
const TRAIL_SECS: f32 = 0.07;
const POPUP_SECS: f32 = 0.9;
const POPUP_RISE: f32 = 30.0;
const PICK_KEYS: [KeyCode; 3] = [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3];

pub(super) fn plugin(app: &mut App) {
    app.load_resource::<GameAssets>();
    app.add_systems(
        OnEnter(Screen::Gameplay),
        (spawn_music, spawn_hud.spawn(), spawn_hint.spawn()),
    );
    app.add_systems(OnEnter(RunPhase::Pick), spawn_pick_overlay);
    app.add_systems(OnEnter(RunPhase::Over), spawn_result_overlay);
    app.add_systems(
        Update,
        (
            record_hole
                .in_set(AppSystems::RecordInput)
                .in_set(PausableSystems)
                .run_if(in_state(RunPhase::Playing)),
            pick_with_keys
                .in_set(AppSystems::RecordInput)
                .run_if(in_state(RunPhase::Pick)),
            (
                (
                    dress_sim_entities,
                    recolor_enemies,
                    show_feedback,
                    draw_flashes,
                    refresh_hud,
                ),
                draw_hole.run_if(in_state(RunPhase::Playing)),
                (tick_lifetimes, animate_popups).in_set(PausableSystems),
            )
                .in_set(AppSystems::Update)
                .run_if(in_state(Screen::Gameplay)),
        ),
    );
}

#[derive(Resource, Asset, Clone, Reflect)]
#[reflect(Resource)]
struct GameAssets {
    #[dependency]
    music: Handle<AudioSource>,
    enemy_mesh: Handle<Mesh>,
    core_mesh: Handle<Mesh>,
    enemy: Handle<ColorMaterial>,
    enemy_fast: Handle<ColorMaterial>,
    core: Handle<ColorMaterial>,
}

impl FromWorld for GameAssets {
    fn from_world(world: &mut World) -> Self {
        let music = world
            .resource::<AssetServer>()
            .load("audio/music/Fluffing A Duck.ogg");
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let enemy_mesh = meshes.add(Circle::new(ENEMY_RADIUS));
        let core_mesh = meshes.add(Circle::new(CORE_RADIUS));
        let mut materials = world.resource_mut::<Assets<ColorMaterial>>();
        Self {
            music,
            enemy_mesh,
            core_mesh,
            enemy: materials.add(ENEMY_FILL),
            enemy_fast: materials.add(ENEMY_FAST),
            core: materials.add(CORE_FILL),
        }
    }
}

#[derive(Component, Default, Clone)]
struct HudText;

#[derive(Component, Default, Clone)]
struct HintText;

/// Despawns the entity when the timer runs out.
#[derive(Component)]
struct Lifetime(Timer);

/// A short text that rises and fades.
#[derive(Component)]
struct Popup;

/// A ring that grows from `from` to `to` while it fades.
#[derive(Component)]
struct Flash {
    pos: Vec2,
    from: f32,
    to: f32,
    color: Color,
}

fn spawn_music(mut commands: Commands, assets: Res<GameAssets>) {
    commands.spawn_scene(bsn! {
        #GameplayMusic
        @music(assets.music.clone())
        DespawnOnExit<Screen>(Screen::Gameplay)
    });
}

fn spawn_hud() -> impl Scene {
    bsn! {
        @widget::label("")
        Node {
            position_type: PositionType::Absolute,
            left: px(16),
            top: px(12),
        }
        HudText
        DespawnOnExit<Screen>(Screen::Gameplay)
    }
}

fn spawn_hint() -> impl Scene {
    bsn! {
        Node {
            position_type: PositionType::Absolute,
            bottom: px(28),
            width: percent(100),
            justify_content: JustifyContent::Center,
        }
        DespawnOnExit<Screen>(Screen::Gameplay)
        Children [
            @widget::label("")
            HintText
        ]
    }
}

fn spawn_pick_overlay(mut commands: Commands, run: Res<Run>) {
    let title = format!("Wave {} cleared", run.wave);
    let choices = run
        .offered
        .iter()
        .enumerate()
        .map(|(index, def)| {
            let name = format!("{}. {}", index + 1, def.name);
            Box::new(bsn! {
                Node {
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: px(6),
                }
                Children [
                    @widget::button(name, move |_: On<PointerClick>, mut commands: Commands| {
                        commands.run_system_cached_with(choose_mod, index);
                    })
                    --
                    @widget::label(def.desc)
                ]
            })
        })
        .collect::<Vec<_>>();
    commands.spawn_scene(bsn! {
        @widget::ui_root("Pick Overlay")
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6))
        DespawnOnExit<RunPhase>(RunPhase::Pick)
        Children [
            @widget::header(title)
            --
            @widget::label("Core +1. Pick one (1 / 2 / 3)")
            --
            { choices }
        ]
    });
}

fn spawn_result_overlay(mut commands: Commands, run: Res<Run>) {
    let summary = format!(
        "Wave {}   Score {}   Kills {}   {:.0}s",
        run.wave, run.score, run.kills, run.elapsed
    );
    commands.spawn_scene(bsn! {
        @widget::ui_root("Result Overlay")
        DespawnOnExit<RunPhase>(RunPhase::Over)
        Children [
            @widget::header("Core destroyed")
            --
            @widget::label(summary)
            --
            @widget::button("Retry", retry)
            --
            @widget::button("Quit to title", quit_to_title)
        ]
    });
}

fn retry(_: On<PointerClick>, mut next_phase: ResMut<NextState<RunPhase>>) {
    next_phase.set(RunPhase::Playing);
}

fn quit_to_title(_: On<PointerClick>, mut next_screen: ResMut<NextState<Screen>>) {
    next_screen.set(Screen::Title);
}

fn pick_with_keys(mut commands: Commands, keys: Res<ButtonInput<KeyCode>>) {
    for (index, key) in PICK_KEYS.into_iter().enumerate() {
        if keys.just_pressed(key) {
            commands.run_system_cached_with(choose_mod, index);
        }
    }
}

fn record_hole(
    time: Res<Time>,
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &GlobalTransform)>,
    mut hole: ResMut<BlackHole>,
) {
    let (camera, camera_transform) = camera.into_inner();
    hole.hold(mouse.pressed(MouseButton::Left), time.delta_secs());
    if let Some(pos) = window
        .cursor_position()
        .and_then(|cursor| camera.viewport_to_world_2d(camera_transform, cursor).ok())
    {
        hole.pos = pos;
    }
}

fn dress_sim_entities(
    mut commands: Commands,
    assets: Res<GameAssets>,
    enemies: Query<Entity, Added<Enemy>>,
    cores: Query<Entity, Added<Core>>,
) {
    for entity in &enemies {
        commands.entity(entity).insert((
            Mesh2d(assets.enemy_mesh.clone()),
            MeshMaterial2d(assets.enemy.clone()),
        ));
    }
    for entity in &cores {
        commands.entity(entity).insert((
            Mesh2d(assets.core_mesh.clone()),
            MeshMaterial2d(assets.core.clone()),
        ));
    }
}

/// Enemies fast enough to kill on contact are drawn brighter.
fn recolor_enemies(
    assets: Res<GameAssets>,
    run: Res<Run>,
    mut enemies: Query<(&Velocity, &mut MeshMaterial2d<ColorMaterial>), With<Enemy>>,
) {
    for (velocity, mut material) in &mut enemies {
        let wanted = if velocity.0.length() > run.mods.kill_speed {
            &assets.enemy_fast
        } else {
            &assets.enemy
        };
        if material.0 != *wanted {
            material.0 = wanted.clone();
        }
    }
}

/// The pull radius, the hole, tethers to grabbed enemies, and trails behind fast ones.
fn draw_hole(
    mut gizmos: Gizmos,
    hole: Res<BlackHole>,
    run: Res<Run>,
    enemies: Query<(&Transform, &Velocity), With<Enemy>>,
) {
    let radius = run.mods.radius;
    let (field_alpha, ring_alpha) = if hole.active { (0.5, 1.0) } else { (0.15, 0.5) };
    gizmos
        .circle_2d(hole.pos, radius, HOLE_RING.with_alpha(field_alpha))
        .resolution(64);
    let growth = (hole.hold_secs * HOLE_RING_GROWTH).min(HOLE_RING_MAX_GROWTH);
    gizmos.circle_2d(
        hole.pos,
        HOLE_RING_RADIUS + growth,
        HOLE_RING.with_alpha(ring_alpha),
    );
    for (transform, velocity) in &enemies {
        let pos = transform.translation.xy();
        if hole.grabs(pos, radius) {
            gizmos.line_2d(pos, hole.pos, HOLE_RING.with_alpha(0.25));
        }
        if velocity.0.length() > run.mods.kill_speed {
            gizmos.line_2d(
                pos,
                pos - velocity.0 * TRAIL_SECS,
                Color::WHITE.with_alpha(0.55),
            );
        }
    }
}

fn show_feedback(mut commands: Commands, mut feedback: ResMut<Feedback>) {
    for event in feedback.0.drain(..) {
        match event {
            FeedbackEvent::Kill { pos, score, combo } => {
                commands.spawn(flash(pos, 6.0, 40.0, Color::WHITE.with_alpha(0.9), 0.22));
                commands.spawn(popup(
                    pos + Vec2::Y * 14.0,
                    format!("+{score} x{combo}"),
                    Color::WHITE,
                ));
            }
            FeedbackEvent::CoreHit => {
                let ring = CORE_HIT.with_alpha(0.9);
                commands.spawn(flash(
                    Vec2::ZERO,
                    CORE_RADIUS,
                    CORE_RADIUS + 30.0,
                    ring,
                    0.3,
                ));
                commands.spawn(popup(Vec2::Y * 40.0, "-1".into(), CORE_HIT));
            }
            FeedbackEvent::Slam { pos, radius } => {
                commands.spawn(flash(pos, 12.0, radius, HOLE_RING.with_alpha(0.8), 0.28));
            }
        }
    }
}

fn flash(pos: Vec2, from: f32, to: f32, color: Color, secs: f32) -> impl Bundle {
    (
        Flash {
            pos,
            from,
            to,
            color,
        },
        Lifetime(Timer::from_seconds(secs, TimerMode::Once)),
        DespawnOnExit(Screen::Gameplay),
    )
}

fn popup(pos: Vec2, text: String, color: Color) -> impl Bundle {
    (
        Popup,
        Text2d::new(text),
        TextFont::from_font_size(15.0),
        TextColor(color),
        Transform::from_translation(pos.extend(2.0)),
        Lifetime(Timer::from_seconds(POPUP_SECS, TimerMode::Once)),
        DespawnOnExit(Screen::Gameplay),
    )
}

fn draw_flashes(mut gizmos: Gizmos, flashes: Query<(&Flash, &Lifetime)>) {
    for (flash, lifetime) in &flashes {
        let k = lifetime.0.fraction();
        let alpha = flash.color.alpha() * (1.0 - k);
        let radius = flash.from + (flash.to - flash.from) * k;
        gizmos.circle_2d(flash.pos, radius, flash.color.with_alpha(alpha));
    }
}

fn tick_lifetimes(
    mut commands: Commands,
    time: Res<Time>,
    mut lifetimes: Query<(Entity, &mut Lifetime)>,
) {
    for (entity, mut lifetime) in &mut lifetimes {
        if lifetime.0.tick(time.delta()).is_finished() {
            commands.entity(entity).despawn();
        }
    }
}

fn animate_popups(
    time: Res<Time>,
    mut popups: Query<(&Lifetime, &mut Transform, &mut TextColor), With<Popup>>,
) {
    for (lifetime, mut transform, mut color) in &mut popups {
        transform.translation.y += POPUP_RISE / POPUP_SECS * time.delta_secs();
        color
            .0
            .set_alpha((lifetime.0.remaining_secs() * 1.5).min(1.0));
    }
}

fn refresh_hud(
    run: Res<Run>,
    phase: Res<State<RunPhase>>,
    core: Single<&Health, With<Core>>,
    enemies: Query<(), With<Enemy>>,
    mut hud: Single<&mut Text, With<HudText>>,
    mut hint: Single<&mut Text, (With<HintText>, Without<HudText>)>,
) {
    let alive = enemies.iter().count();
    hud.0 = format!(
        "Wave {}   Score {}   Combo x{}   Core {}/{}\nEnemies {} (+{} waiting)   {:.0}s",
        run.wave,
        run.score,
        run.combo,
        core.0,
        run.mods.core_max,
        alive,
        run.plan.waiting(),
        run.elapsed
    );
    hint.0 = if *phase.get() == RunPhase::Playing {
        hint_text(&run, alive)
    } else {
        ""
    }
    .into();
}

fn hint_text(run: &Run, alive: usize) -> &'static str {
    if run.wave == 1 && run.kills == 0 {
        "Hold the mouse between two groups. Enemies that collide hard kill each other."
    } else if run.wave == 1 {
        "Gather them, then let go to slam. Throw them away from the core."
    } else if run.wave == 2 && run.wave_kills == 0 {
        "Only enemies inside the circle are pulled. Never pull across the core."
    } else if run.wave <= 3 && (1..=2).contains(&alive) && run.plan.exhausted() {
        "A lone enemy dies if you slam it hard into the edge of the screen."
    } else {
        ""
    }
}
