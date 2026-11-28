//! How a run looks and how the mouse drives it.

use bevy::{prelude::*, window::PrimaryWindow};

use crate::{
    AppSystems, PausableSystems,
    asset_tracking::LoadResource,
    audio::music,
    game::sim::{
        BlackHole, CORE_RADIUS, Core, Enemy, Feedback, FeedbackEvent, Health, Kind, Run, RunPhase,
        Velocity, choose_mod,
    },
    screens::Screen,
    theme::{
        palette::{
            CORE_FILL, CORE_HIT, ENEMY_BOMB, ENEMY_BOULDER, ENEMY_DART, ENEMY_FILL, ENEMY_REPULSOR,
            ENEMY_SHIELD, HOLE_RING,
        },
        widget,
    },
};

const HOLE_RING_RADIUS: f32 = 10.0;
const HOLE_RING_GROWTH: f32 = 8.0;
const HOLE_RING_MAX_GROWTH: f32 = 6.0;
const TRAIL_SECS: f32 = 0.07;
const FAST_RING_GAP: f32 = 2.0;
const SHIELD_RING_GAP: f32 = 5.0;
const BLAST_PULSE_RATE: f32 = 8.0;
const PIP_SIZE: Vec2 = vec2(3.0, 4.0);
const PIP_SPACING: f32 = 5.0;
const INTRO_HINT_SECS: f32 = 9.0;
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
                    draw_enemy_marks,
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
    /// Indexed by [`Kind`], as is `enemy_materials`.
    enemy_meshes: [Handle<Mesh>; 6],
    enemy_materials: [Handle<ColorMaterial>; 6],
    core_mesh: Handle<Mesh>,
    core: Handle<ColorMaterial>,
}

impl FromWorld for GameAssets {
    fn from_world(world: &mut World) -> Self {
        let music = world
            .resource::<AssetServer>()
            .load("audio/music/Fluffing A Duck.ogg");
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let enemy_meshes = Kind::ALL.map(|kind| meshes.add(Circle::new(kind.def().radius)));
        let core_mesh = meshes.add(Circle::new(CORE_RADIUS));
        let mut materials = world.resource_mut::<Assets<ColorMaterial>>();
        Self {
            music,
            enemy_meshes,
            enemy_materials: Kind::ALL.map(|kind| materials.add(kind_color(kind))),
            core_mesh,
            core: materials.add(CORE_FILL),
        }
    }
}

fn kind_color(kind: Kind) -> Color {
    match kind {
        Kind::Normal => ENEMY_FILL,
        Kind::Dart => ENEMY_DART,
        Kind::Boulder => ENEMY_BOULDER,
        Kind::Bomb => ENEMY_BOMB,
        Kind::Shield => ENEMY_SHIELD,
        Kind::Repulsor => ENEMY_REPULSOR,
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
    let title = format!("{}웨이브 클리어", run.wave);
    let prompt = if run.clear_heals() {
        "코어 +1. 하나를 고르세요 (1 / 2 / 3)"
    } else {
        "하나를 고르세요 (1 / 2 / 3)"
    };
    let coming = Kind::introduced_in(run.wave + 1).map(|kind| {
        let text = format!("다음 웨이브부터 {} 등장", kind.def().name);
        let color = kind_color(kind);
        bsn! {
            @widget::label(text)
            TextColor(color)
        }
    });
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
            @widget::label(prompt)
            --
            { coming }
            --
            { choices }
        ]
    });
}

fn spawn_result_overlay(mut commands: Commands, run: Res<Run>) {
    let summary = format!(
        "{}웨이브   점수 {}   처치 {}   {:.0}초",
        run.wave, run.score, run.kills, run.elapsed
    );
    commands.spawn_scene(bsn! {
        @widget::ui_root("Result Overlay")
        DespawnOnExit<RunPhase>(RunPhase::Over)
        Children [
            @widget::header("코어 파괴됨")
            --
            @widget::label(summary)
            --
            @widget::button("다시 하기", retry)
            --
            @widget::button("타이틀로", quit_to_title)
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
    enemies: Query<(Entity, &Kind), Added<Enemy>>,
    cores: Query<Entity, Added<Core>>,
) {
    for (entity, kind) in &enemies {
        commands.entity(entity).insert((
            Mesh2d(assets.enemy_meshes[*kind as usize].clone()),
            MeshMaterial2d(assets.enemy_materials[*kind as usize].clone()),
        ));
    }
    for entity in &cores {
        commands.entity(entity).insert((
            Mesh2d(assets.core_mesh.clone()),
            MeshMaterial2d(assets.core.clone()),
        ));
    }
}

/// Rings that tell the kinds apart, and pips for the health left on tough ones.
fn draw_enemy_marks(
    mut gizmos: Gizmos,
    run: Res<Run>,
    enemies: Query<(&Kind, &Health, &Transform), With<Enemy>>,
) {
    let pulse = 0.9 + 0.1 * (BLAST_PULSE_RATE * run.elapsed).sin();
    for (kind, health, transform) in &enemies {
        let def = kind.def();
        let pos = transform.translation.xy();
        let color = kind_color(*kind);
        if let Some(radius) = def.repel {
            gizmos.circle_2d(pos, radius, color.with_alpha(0.18));
        }
        if let Some(blast) = def.blast {
            gizmos.circle_2d(pos, blast.radius * pulse, color.with_alpha(0.25));
        }
        if def.kill_mul > 1.0 {
            gizmos.circle_2d(pos, def.radius + SHIELD_RING_GAP, color);
        }
        if def.hp > 1 {
            for pip in 0..health.0 {
                let offset = vec2(PIP_SPACING * (f32::from(pip) - 1.0), 0.0);
                gizmos.rect_2d(pos + offset, PIP_SIZE, Color::BLACK);
            }
        }
    }
}

/// The pull radius, the hole, tethers to grabbed enemies, and rings and trails on fast ones.
fn draw_hole(
    mut gizmos: Gizmos,
    hole: Res<BlackHole>,
    run: Res<Run>,
    enemies: Query<(&Kind, &Transform, &Velocity), With<Enemy>>,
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
    for (kind, transform, velocity) in &enemies {
        let pos = transform.translation.xy();
        if hole.grabs(pos, radius) {
            gizmos.line_2d(pos, hole.pos, HOLE_RING.with_alpha(0.25));
        }
        if velocity.0.length() > run.mods.kill_speed {
            gizmos.circle_2d(pos, kind.def().radius + FAST_RING_GAP, Color::WHITE);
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
            FeedbackEvent::Kill {
                pos,
                score,
                combo,
                tag,
            } => {
                commands.spawn(flash(pos, 6.0, 40.0, Color::WHITE.with_alpha(0.9), 0.22));
                let text = if tag.is_empty() {
                    format!("+{score} x{combo}")
                } else {
                    format!("+{score} x{combo} {tag}")
                };
                commands.spawn(popup(pos + Vec2::Y * 14.0, text, Color::WHITE));
            }
            FeedbackEvent::CoreHit { amount, blast } => {
                let (reach, secs, text) = if blast {
                    (40.0, 0.35, format!("-{amount} 폭발"))
                } else {
                    (30.0, 0.3, format!("-{amount}"))
                };
                let ring = CORE_HIT.with_alpha(0.9);
                commands.spawn(flash(
                    Vec2::ZERO,
                    CORE_RADIUS,
                    CORE_RADIUS + reach,
                    ring,
                    secs,
                ));
                commands.spawn(popup(Vec2::Y * 40.0, text, CORE_HIT));
            }
            FeedbackEvent::Blast { pos, radius } => {
                commands.spawn(flash(pos, 10.0, radius, ENEMY_BOMB.with_alpha(0.9), 0.35));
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
        "{}웨이브   점수 {}   콤보 x{}   코어 {}/{}\n적 {} (대기 +{})   {:.0}초",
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
    let intro = Kind::introduced_in(run.wave)
        .filter(|_| run.elapsed - run.plan.started_at < INTRO_HINT_SECS);
    if let Some(kind) = intro {
        kind.def().hint
    } else if run.wave == 1 && run.kills == 0 {
        "두 무리 사이에 커서를 두고 누르고 있어 보세요. 세게 부딪히는 파편끼리 죽습니다."
    } else if run.wave == 1 {
        "당겨서 모은 뒤 떼면 밀쳐냅니다. 코어에서 먼 쪽으로 던지세요."
    } else if run.wave == 2 && run.wave_kills == 0 {
        "커서 주변의 원 안에 있는 파편만 끌려옵니다. 코어 건너편에서 당기지 마세요."
    } else if run.wave <= 3 && (1..=2).contains(&alive) && run.plan.exhausted() {
        "혼자 남은 파편은 당겼다가 화면 가장자리로 세게 던지면 죽습니다."
    } else {
        ""
    }
}
