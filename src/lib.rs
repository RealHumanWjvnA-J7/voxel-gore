//! Voxel Gore: bodies that hits carve, limbs that come off, and ragdolls.
//!
//! The server decides ([`server`]) and each client draws by its own settings ([`client`]). The
//! rest is plain logic with no game in it: which bodies there are ([`model`]), their voxels
//! ([`voxel`]), what a hit is ([`damage`]) and does ([`carve`]), and how pieces fall
//! ([`ragdoll`]).
mod artery;
mod blood;
mod carve;
mod client;
mod coat;
mod config;
mod cut;
mod dress;
mod damage;
mod gibs;
mod math;
mod mesh;
mod model;
mod nerve;
mod ragdoll;
mod rig;
mod server;
mod soil;
mod stain;
mod state;
mod tread;
pub mod views;
mod vitals;
mod voxel;

use mod_api::*;
use state::{Carry, Splash, Strike};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

const ID: &str = "voxel_gore";
const CARRY_KEY: &str = "carry";
const XRAY_KEY: &str = "xray";
const XRAY_NEXT_KEY: &str = "xray_next";
const VITALS_KEY: &str = "vitals";

#[derive(Default)]
struct Mod {
    server: Arc<server::Server>,
    client: Arc<client::Client>,
    strike: OnceLock<ToServer<Strike>>,
    carry: OnceLock<ToServer<Carry>>,
    look: OnceLock<ToServer<vitals::Look>>,
    /// The key is held since the last tick.
    held: AtomicBool,
    /// So are the X-ray's two and the panel's.
    sights: [AtomicBool; 3],
}

impl Mod {
    /// Picks up the body this player looks at, or puts down the one they carry.
    fn carry_key(&self, host: &mut dyn ClientHost) {
        let mut pressed = false;
        // A held key goes on giving clicks: only the first counts.
        while host.consume_click(ID, CARRY_KEY) {
            pressed = true;
        }
        let was = self.held.swap(host.is_down(ID, CARRY_KEY), Ordering::Relaxed);
        if !pressed || was {
            return;
        }
        let body = self.client.carried(host).or_else(|| self.client.struck(host));
        if let (Some(body), Some(carry)) = (body, self.carry.get()) {
            // A server without this mod has no bodies either.
            let _ = carry.send(host, &Carry { body: body as i32 });
        }
    }
    fn rules(&self, config: &ConfigFile) {
        if config.mod_id != ID {
            return;
        }
        for problem in self.server.set_config(&config.text) {
            note(&format!("{}: {problem}", config.file));
        }
    }
}

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn register(&self, r: &mut dyn Registrar, context: &RegistrationContext) {
        for built in config::settings() {
            let key = built.spec.key.clone();
            if let Err(e) = r.register_setting(built.spec) {
                context.warn("voxel_gore.problem.setting", &[&key, &format!("{e:?}")]);
            } else if let Some(category) = built.category
                && let Err(e) = r.categorize_setting(&key, &category)
            {
                context.warn("voxel_gore.problem.setting", &[&key, &format!("{e:?}")]);
            }
        }
        let _ = self.client.dust.set(r.particle_key("minecraft:dust"));
        let _ = self.client.smoke.set(r.particle_key("minecraft:smoke"));
        let declared = r.declare_general_entity(
            "remains",
            GeneralEntityCategory::Misc,
            // Clients cull by this size, so it holds a body lying full length. Nothing collides
            // with it, and the crosshair goes through.
            4.0,
            2.0,
            GeneralSavePolicy::NoSave,
            false,
            6,
            KEEP_UP,
            1,
            &[],
        );
        if let Err(e) = declared {
            context.warn("voxel_gore.problem.remains", &[&format!("{e:?}")]);
        }
        let client = self.client.clone();
        let mut payloads = r.payload_handlers();
        // A player without the mod still joins; they see vanilla.
        let mut view = payloads.registrar("7").optional();
        let token = view.play_to_client_typed::<Splash>(
            PayloadId("voxel_gore:splash".into()),
            move |splash, cx| {
                let host = cx.client_host().map_err(|e| format!("{e:?}"))?;
                client.splash(host, &splash);
                Ok(())
            },
        );
        let _ = server::SPLASH.set(token);
        let client = self.client.clone();
        let chart = view.play_to_client_typed::<vitals::Chart>(
            PayloadId("voxel_gore:chart".into()),
            move |chart, _| {
                client.chart(chart);
                Ok(())
            },
        );
        let _ = server::CHART.set(chart);
        let server = self.server.clone();
        let look = view.play_to_server_typed::<vitals::Look>(PayloadId("voxel_gore:look".into()), move |look, cx| {
            let player = cx.player().map_err(|e| format!("{e:?}"))?;
            server.look(player.uuid(), look.id.max(0) as u32);
            Ok(())
        });
        let _ = self.look.set(look);
        let server = self.server.clone();
        let strike = view.play_to_server_typed::<Strike>(
            PayloadId("voxel_gore:strike".into()),
            move |_, cx| {
                let player = cx.player().map_err(|e| format!("{e:?}"))?;
                server.strike(player.uuid());
                Ok(())
            },
        );
        let _ = self.strike.set(strike);
        let server = self.server.clone();
        let carry = view.play_to_server_typed::<Carry>(
            PayloadId("voxel_gore:carry".into()),
            move |_, cx| {
                let player = cx.player().map_err(|e| format!("{e:?}"))?;
                server.carry(player.uuid());
                Ok(())
            },
        );
        let _ = self.carry.set(carry);
        r.register_key_mapping(
            KeyRegistration::new(CARRY_KEY, "key.keyboard.n")
                .label("voxel_gore.key.carry")
                .context(KeyConflictContext::InGame),
        );
        for (key, default, label) in [(XRAY_KEY, "key.keyboard.b", "xray"), (XRAY_NEXT_KEY, "key.keyboard.k", "xray_next"), (VITALS_KEY, "key.keyboard.u", "vitals")] {
            r.register_key_mapping(
                KeyRegistration::new(key, default)
                    .label(&format!("voxel_gore.key.{label}"))
                    .context(KeyConflictContext::InGame),
            );
        }
        r.declare_service(&server::ROUNDS);
        let server = self.server.clone();
        r.provide_service(&server::ROUNDS, move || {
            Box::new(server::Told(server.clone()))
        });
    }

    // The rules: a file per world.
    fn register_configs(&self, _: HostSide<'_>, event: &mut RegisterConfigsEvent<'_>) {
        event
            .configs
            .push(Config::new(ID, ConfigKind::Server, config::DEFAULT_TEXT));
    }
    fn config_loading(&self, _: HostSide<'_>, event: &mut ConfigLoadingEvent<'_>) {
        self.rules(event.config);
    }
    fn config_reloading(&self, _: HostSide<'_>, event: &mut ConfigReloadingEvent<'_>) {
        self.rules(event.config);
    }

    // The server.
    fn hears_projectile_impacts(&self, _: &dyn Host, event: &mut HearsProjectileImpactsEvent) {
        event.hears |= self.server.config().preset != config::Preset::Off;
    }
    #[listener(priority = i32::MIN)]
    fn projectile_impact(
        &self,
        host: &mut dyn ServerHost,
        event: &mut ProjectileImpactEvent<'_>,
    ) -> Flow {
        self.server.impact(host, event);
        Flow::Continue
    }
    fn living_damage_post(
        &self,
        level: &mut dyn LevelRandomHost,
        event: &mut LivingDamagePostEvent<'_>,
    ) {
        self.server.hurt(level, event);
    }
    /// Last, so that what armour and other mods make of it is known.
    #[listener(priority = i32::MIN)]
    fn living_damage_pre(&self, level: &mut dyn LevelRandomHost, event: &mut LivingDamagePreEvent<'_>) {
        self.server.softened(level, event);
    }
    /// Last, so a death another mod cancels is never heard.
    #[listener(priority = i32::MIN)]
    fn living_death(&self, host: &mut dyn ServerHost, event: &mut LivingDeathEvent<'_>) -> Flow {
        self.server.died(host, event);
        Flow::Continue
    }
    fn entity_join_level(
        &self,
        _: &mut dyn ServerHost,
        event: &mut EntityJoinLevelEvent<'_>,
    ) -> Flow {
        if model::species_index(event.kind).is_some() {
            self.server.joined(event.entity);
        }
        Flow::Continue
    }
    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        if let Some(player) = host.player(event.player) {
            self.server.joined(player.entity().id());
        }
    }
    fn explosion_start(&self, _: &mut dyn ServerHost, event: &mut ExplosionStartEvent<'_>) -> Flow {
        let e = event.explosion;
        self.server.fuse(e.center, f64::from(e.radius));
        Flow::Continue
    }
    fn explosion_detonate(&self, _: &mut dyn ServerHost, event: &mut ExplosionDetonateEvent<'_>) {
        self.server.blast(event.dimension, event.center);
    }
    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut ServerTickEvent<'_>) {
        if let ServerTickPhase::ServerTickEnd {
            world_running: true,
        } = event.phase
        {
            self.server.tick(host);
        }
    }
    fn server_stopped(&self, _: &mut dyn ServerHost, _: &mut ServerStoppedEvent) {
        self.server.clear();
    }

    // The client.
    fn attachment_changed(&self, host: HostSide<'_>, event: &mut AttachmentChangedEvent<'_>) {
        if let HostSide::Client(_) = host
            && event.namespace == ID
        {
            self.client.changed(event.holder);
        }
    }
    fn client_tick_post(&self, host: &mut dyn ClientHost, _: &mut ClientTickPostEvent) {
        self.client.tick(host);
        self.carry_key(host);
        if let (Some(id), Some(look)) = (self.client.look(host), self.look.get()) {
            // A server without this mod has nothing to tell.
            let _ = look.send(host, &vitals::Look { id: id as i32 });
        }
        for (at, key) in [XRAY_KEY, XRAY_NEXT_KEY, VITALS_KEY].into_iter().enumerate() {
            let mut pressed = false;
            while host.consume_click(ID, key) {
                pressed = true;
            }
            let was = self.sights[at].swap(host.is_down(ID, key), Ordering::Relaxed);
            if pressed && !was {
                match at {
                    2 => self.client.panel_key(),
                    at => self.client.xray(at == 1),
                }
            }
        }
    }
    /// A body on the ground is no target the game knows: a blow at one is this mod's own.
    fn interaction_key_mapping_triggered(
        &self,
        host: &mut dyn ClientHost,
        event: &mut InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        if event.key != InteractionKey::Attack
            || event.cancelled
            || matches!(host.crosshair_target(), Some(CrosshairTarget::Entity { .. }))
        {
            return Flow::Continue;
        }
        let Some(body) = self.client.struck(host) else {
            return Flow::Continue;
        };
        if event.attempt == InteractionAttempt::Press
            && let Some(strike) = self.strike.get()
            && strike.send(host, &Strike { body: body as i32 }).is_err()
        {
            // The server is without this mod.
            return Flow::Continue;
        }
        // It swings, and what is behind the body isn't dug.
        Flow::Cancel
    }
    fn setting_changed(&self, _: &mut dyn ClientHost, event: &mut SettingChangedEvent<'_>) {
        if event.mod_id == ID {
            self.client.reread();
        }
    }
    fn client_resources_reloaded(
        &self,
        host: &mut dyn ClientHost,
        _: &mut ClientResourcesReloadedEvent,
    ) {
        self.client.equip(host);
        self.client.reload();
    }
    fn client_entity_leave(&self, _: &mut dyn ClientHost, event: &mut ClientEntityLeaveEvent<'_>) {
        self.client.left(event.entity.id());
    }
    /// Before the new level's entities come, whichever way the old one went.
    fn client_level_load(&self, _: &mut dyn ClientHost, _: &mut ClientLevelLoadEvent<'_>) {
        self.client.clear();
    }
    fn client_setup(&self, host: &mut dyn ClientHost, _: &mut ClientSetupEvent) {
        views::watch(&self.client);
        self.client.equip(host);
    }
    fn standalone_models(&self, _: &RegistrationContext, event: &mut StandaloneModelsEvent<'_>) {
        event.models.extend(client::MODELS.map(String::from));
    }
    /// Lying blood: a block's side is one quad, and its colours are read from a buffer. Where the
    /// graphics card can't, it is drawn as plain quads.
    fn register_render_pipelines(
        &self,
        _: &RegistrationContext,
        event: &mut RegisterRenderPipelinesEvent<'_>,
    ) {
        let Ok(id) = Identifier::parse("voxel_gore:stain") else {
            return;
        };
        let stain = RenderPipeline::new(
            id.clone(),
            id,
            PipelineBlend::Translucent,
            WorldDepth::Tested,
        );
        let stain = stain.reads_buffer("stains", client::SHEET_BYTES).optional();
        event.pipelines.push(match PipelineDepthBias::new(-1.0, -10) {
            Some(bias) => stain.depth_bias(bias),
            None => stain,
        });
    }
    fn register_entity_layers(
        &self,
        context: &RegistrationContext,
        event: &mut RegisterEntityLayersEvent<'_>,
    ) {
        let layer = Arc::new(client::Layer(self.client.clone()));
        let kinds = model::SPECIES
            .iter()
            .filter(|s| s.kind != "minecraft:player");
        let targets = kinds
            .map(|s| LayerTarget::Entity(s.kind.into()))
            .chain([PlayerModel::Wide, PlayerModel::Slim].map(LayerTarget::Player));
        for target in targets {
            if let Err(e) = event.layers.add(target, layer.clone()) {
                context.warn("voxel_gore.problem.layer", &[&e]);
            }
        }
    }
    fn render_living_pre(&self, host: &dyn ClientHost, event: &mut RenderLivingPreEvent<'_>) -> Flow {
        if self.client.before(host, event.entity, event.hidden, event.draw) {
            return Flow::Cancel;
        }
        Flow::Continue
    }
    fn render_gui_post(&self, _: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        self.client.panel(event.draw);
    }
    fn render_worn_equipment(&self, host: &dyn ClientHost, event: &mut RenderWornEquipmentEvent<'_>) {
        self.client.worn(host, event.entity, event.equipment);
    }
    fn render_living_tint(&self, host: &dyn ClientHost, event: &mut RenderLivingTintEvent<'_>) {
        if let Some(tint) = self.client.shell(host, event.entity) {
            event.tint = tint;
        }
    }
    /// After a resource pack's own animation: this is how it will be drawn.
    #[listener(priority = i32::MIN)]
    fn living_model_posed(&self, _: &dyn LoopContext, event: &mut LivingModelPosedEvent<'_>) {
        let dying = event.entity.living.as_ref().is_some_and(|l| l.death_time > 0.0);
        self.client.posed(event.entity.id, dying, event.layer, event.model);
    }
    fn render_arm(&self, _: &dyn ClientHost, event: &mut RenderArmEvent<'_>) -> Flow {
        if !event.cancelled {
            self.client.arm(event.player_entity_id as u32, event.left, event.draw);
        }
        Flow::Continue
    }
    /// Last, so that a mod that draws the hand itself goes first.
    #[listener(priority = i32::MIN)]
    fn render_hand(&self, host: &dyn ClientHost, event: &mut RenderHandEvent<'_, '_>) -> Flow {
        if !event.cancelled && self.client.hand(host, event.render, event.draw) {
            return Flow::Cancel;
        }
        Flow::Continue
    }
    fn register_entity_renderers(
        &self,
        _: &RegistrationContext,
        event: &mut RegisterEntityRenderersEvent<'_>,
    ) {
        let bodies = Arc::new(client::Bodies(self.client.clone()));
        event.renderers.register(state::REMAINS_KIND.into(), bodies);
    }
    fn submit_custom_geometry(
        &self,
        _: &dyn ClientHost,
        event: &mut SubmitCustomGeometryEvent<'_>,
    ) {
        let view = event.view;
        self.client
            .blood(view.camera, view.partial_tick, event.draw);
    }
}

/// A line in the console. The API gives mods no logger, and a `log` crate of the mod's own would be
/// a copy that nothing listens to.
fn note(text: &str) {
    eprintln!("[voxel_gore] {text}");
}

/// Ticks between the game's own position updates of a body: its key frames carry the rest.
const KEEP_UP: i32 = 10;

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::testing::{FakeHost, with_mods};

    #[test]
    fn a_death_is_heard_through_the_game_s_own_dispatch() {
        let mods = vec![ModEntry::new(ID, Box::new(Mod::default()))];
        with_mods(mods.into(), || {
            let mut host = FakeHost::new();
            let source = HurtSource {
                damage_type: "minecraft:fall",
                causing: 0,
                direct: 0,
                position: None,
            };
            let mut cancelled = false;
            dispatch_living_death(
                &mut host,
                9,
                "minecraft:zombie",
                &source,
                None,
                &mut cancelled,
            );
            assert!(!cancelled, "this mod never keeps anything alive");
        });
    }
}
