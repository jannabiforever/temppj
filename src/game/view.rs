//! How a run looks and how the mouse drives it.

use bevy::{prelude::*, window::PrimaryWindow};

use crate::{
    AppSystems, PausableSystems,
    asset_tracking::LoadResource,
    audio::music,
    game::sim::{BlackHole, CORE_RADIUS, Core, ENEMY_RADIUS, Enemy, Health, Run, RunPhase},
    screens::Screen,
    theme::{
        palette::{CORE_FILL, ENEMY_FILL, HOLE_RING},
        widget,
    },
};

const HOLE_RING_INNER: f32 = 16.0;
const HOLE_RING_OUTER: f32 = 20.0;
const HOLE_RING_IDLE_ALPHA: f32 = 0.3;

pub(super) fn plugin(app: &mut App) {
    app.load_resource::<GameAssets>();
    app.add_systems(OnEnter(Screen::Gameplay), spawn_music);
    app.add_systems(
        OnEnter(RunPhase::Playing),
        (spawn_hole_ring, spawn_hud.spawn()),
    );
    app.add_systems(OnEnter(RunPhase::Over), spawn_result_overlay);
    app.add_systems(
        Update,
        (
            record_hole
                .in_set(AppSystems::RecordInput)
                .in_set(PausableSystems),
            (dress_sim_entities, follow_hole, refresh_hud).in_set(AppSystems::Update),
        )
            .run_if(in_state(RunPhase::Playing)),
    );
}

#[derive(Resource, Asset, Clone, Reflect)]
#[reflect(Resource)]
struct GameAssets {
    #[dependency]
    music: Handle<AudioSource>,
    enemy_mesh: Handle<Mesh>,
    core_mesh: Handle<Mesh>,
    hole_mesh: Handle<Mesh>,
    enemy: Handle<ColorMaterial>,
    core: Handle<ColorMaterial>,
    hole_held: Handle<ColorMaterial>,
    hole_idle: Handle<ColorMaterial>,
}

impl FromWorld for GameAssets {
    fn from_world(world: &mut World) -> Self {
        let music = world
            .resource::<AssetServer>()
            .load("audio/music/Fluffing A Duck.ogg");
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let enemy_mesh = meshes.add(Circle::new(ENEMY_RADIUS));
        let core_mesh = meshes.add(Circle::new(CORE_RADIUS));
        let hole_mesh = meshes.add(Annulus::new(HOLE_RING_INNER, HOLE_RING_OUTER));
        let mut materials = world.resource_mut::<Assets<ColorMaterial>>();
        Self {
            music,
            enemy_mesh,
            core_mesh,
            hole_mesh,
            enemy: materials.add(ENEMY_FILL),
            core: materials.add(CORE_FILL),
            hole_held: materials.add(HOLE_RING),
            hole_idle: materials.add(HOLE_RING.with_alpha(HOLE_RING_IDLE_ALPHA)),
        }
    }
}

#[derive(Component)]
struct HoleRing;

#[derive(Component, Default, Clone)]
struct HudText;

fn spawn_music(mut commands: Commands, assets: Res<GameAssets>) {
    commands.spawn_scene(bsn! {
        #GameplayMusic
        @music(assets.music.clone())
        DespawnOnExit<Screen>(Screen::Gameplay)
    });
}

fn spawn_hole_ring(mut commands: Commands, assets: Res<GameAssets>) {
    commands.spawn((
        HoleRing,
        Mesh2d(assets.hole_mesh.clone()),
        MeshMaterial2d(assets.hole_idle.clone()),
        Transform::from_xyz(0.0, 0.0, 1.0),
        DespawnOnExit(RunPhase::Playing),
    ));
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
        DespawnOnExit<RunPhase>(RunPhase::Playing)
    }
}

fn spawn_result_overlay(mut commands: Commands, run: Res<Run>) {
    let summary = format!(
        "Score {}   Kills {}   {:.0}s",
        run.score, run.kills, run.elapsed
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

fn record_hole(
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &GlobalTransform)>,
    mut hole: ResMut<BlackHole>,
) {
    let (camera, camera_transform) = camera.into_inner();
    hole.active = mouse.pressed(MouseButton::Left);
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

fn follow_hole(
    hole: Res<BlackHole>,
    assets: Res<GameAssets>,
    ring: Single<(&mut Transform, &mut MeshMaterial2d<ColorMaterial>), With<HoleRing>>,
) {
    let (mut transform, mut material) = ring.into_inner();
    transform.translation = hole.pos.extend(transform.translation.z);
    material.0 = if hole.active {
        assets.hole_held.clone()
    } else {
        assets.hole_idle.clone()
    };
}

fn refresh_hud(
    run: Res<Run>,
    core: Single<&Health, With<Core>>,
    mut hud: Single<&mut Text, With<HudText>>,
) {
    hud.0 = format!(
        "Score {}   Combo x{}   Core {}   {:.0}s",
        run.score, run.combo, core.0, run.elapsed
    );
}
