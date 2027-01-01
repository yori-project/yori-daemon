//! Orphaned legacy-instance planning, preservation, and recovery verification
//! helpers shared by `reset_state` and `op_state`.

use anyhow::{Result, bail};
use yori_sandbox::{ActiveState, IdentityLoad, LifecycleIntent, SandboxManager};

/// Inspect a non-active legacy v0.2.x sandbox instance on disk when `active`
/// tracks native generations (`active.legacy_dir.is_none()`).
///
/// Returns:
/// - `Ok(None)` when no non-active legacy instance exists (or `active` already owns it),
/// - `Ok(Some(Some(key)))` when a legacy instance exists with an unambiguous valid key,
/// - `Ok(Some(None))` when a legacy instance exists without a readable key,
/// - `Err(_)` when legacy `identity.json` and `state.json` disagree.
pub(super) fn detect_non_active_legacy_for_reset(
    mgr: &SandboxManager,
    active: &ActiveState,
) -> Result<Option<Option<String>>> {
    if active.legacy_dir.is_some() {
        return Ok(None);
    }
    let Some(legacy_dir) = yori_sandbox::instance::detect_legacy_instance_with_lock(mgr.paths())? else {
        return Ok(None);
    };
    match yori_sandbox::identity::load_legacy_dir_identity_for_reset(&legacy_dir) {
        IdentityLoad::Valid(id) => Ok(Some(Some(id.public_key))),
        IdentityLoad::Corrupt(why) if why.contains("disagrees") => {
            bail!("{why}; inspect legacy identity files before resetting")
        }
        IdentityLoad::Missing | IdentityLoad::Corrupt(_) => Ok(Some(None)),
    }
}

/// Record a preserved non-active legacy instance's key (or unidentified flag)
/// so scoped native resets never prune its `trust.json` sandbox machine entry.
pub(super) fn append_preserved_legacy_scope(
    mgr: &SandboxManager,
    active: &ActiveState,
    sweep_legacy: bool,
    preserved_keys: &mut Vec<yori_net::PublicKey>,
    preserved_has_unidentified: &mut bool,
) {
    if sweep_legacy || active.legacy_dir.is_some() {
        return;
    }
    match detect_non_active_legacy_for_reset(mgr, active) {
        Ok(None) => {}
        Ok(Some(Some(k))) => {
            if let Ok(pk) = yori_sandbox::parse_public_key(&k)
                && !preserved_keys.contains(&pk)
            {
                preserved_keys.push(pk);
            }
        }
        Ok(Some(None)) | Err(_) => *preserved_has_unidentified = true,
    }
}

/// Verify an interrupted `Resetting { sweep_legacy: true, .. }` intent against
/// any remaining non-active legacy instance directory on disk.
pub(super) fn verify_legacy_sweep_identity(
    mgr: &SandboxManager,
    active: &ActiveState,
    public_key: Option<&str>,
    extra_public_keys: &[String],
    sweep_legacy: bool,
) -> Result<()> {
    if !sweep_legacy || active.legacy_dir.is_some() {
        return Ok(());
    }
    let Some(disk_key) = detect_non_active_legacy_for_reset(mgr, active)? else {
        return Ok(());
    };
    if let Some(key) = disk_key
        && public_key != Some(key.as_str())
        && !extra_public_keys.iter().any(|k| k == &key)
    {
        bail!("legacy sandbox identity changed since reset started; inspect active.json before resetting");
    }
    Ok(())
}

/// Planned non-active legacy sweep outcome for `--all-generations` resets.
pub(super) struct LegacySweepPlan {
    pub sweep_legacy: bool,
    pub legacy_key: Option<String>,
    pub unidentified: bool,
}

pub(super) fn plan_non_active_legacy_sweep(
    mgr: &SandboxManager,
    active: &ActiveState,
    all_generations: bool,
) -> Result<LegacySweepPlan> {
    let prior_sweep = matches!(&active.intent, Some(LifecycleIntent::Resetting { sweep_legacy: true, .. }));
    if !all_generations {
        return Ok(LegacySweepPlan { sweep_legacy: false, legacy_key: None, unidentified: false });
    }
    match detect_non_active_legacy_for_reset(mgr, active)? {
        Some(Some(k)) => Ok(LegacySweepPlan { sweep_legacy: true, legacy_key: Some(k), unidentified: false }),
        Some(None) => Ok(LegacySweepPlan { sweep_legacy: true, legacy_key: None, unidentified: true }),
        None => Ok(LegacySweepPlan { sweep_legacy: prior_sweep, legacy_key: None, unidentified: false }),
    }
}

pub(super) fn check_reset_recovery_scope(active: &ActiveState, orphan_only: bool, generation: u64) -> Result<bool> {
    let active_matches = !orphan_only && active.active_generation == Some(generation);
    let orphan_only_sweep = orphan_only && active.active_generation.is_none();
    if !active_matches && !orphan_only_sweep {
        bail!(reset_generation_conflict_message(orphan_only, generation, active.active_generation));
    }
    Ok(active_matches)
}

fn reset_generation_conflict_message(orphan_only: bool, intent_gen: u64, active_gen: Option<u64>) -> String {
    if orphan_only {
        format!(
            "conflicting orphan-only sandbox reset intent alongside active generation {active_gen:?}; inspect active.json before resetting"
        )
    } else {
        format!(
            "stale sandbox reset intent for generation {intent_gen} does not match active generation {active_gen:?}; inspect active.json before resetting"
        )
    }
}

pub(super) fn collect_verified_sweep_identities(mgr: &SandboxManager, gens: &[u64]) -> Result<Vec<(u64, String)>> {
    let mut out = Vec::new();
    for &g in gens {
        match mgr.load_generation_identity(g) {
            IdentityLoad::Valid(id) => out.push((g, id.public_key)),
            IdentityLoad::Corrupt(why) if why.contains("declares generation") => {
                bail!("{why}; inspect active.json before resetting");
            }
            IdentityLoad::Missing | IdentityLoad::Corrupt(_) => {}
        }
    }
    Ok(out)
}

pub(super) fn synthetic_recovery_reset_state(mgr: &SandboxManager) -> Result<ActiveState> {
    let gens = yori_sandbox::instance::try_find_existing_generations(&mgr.paths().instance_root())?;
    let max_gen = gens.last().copied().unwrap_or(0);
    let legacy_config_pending = yori_sandbox::instance::has_pending_legacy_config(mgr.paths()).unwrap_or(true);
    let sweep_identities = collect_verified_sweep_identities(mgr, &gens)?;
    if let Some(legacy_dir) = yori_sandbox::instance::detect_legacy_instance_with_lock(mgr.paths())? {
        return synthetic_legacy_recovery_state(legacy_dir, gens, max_gen, legacy_config_pending, sweep_identities);
    }
    let primary_key =
        gens.last().copied().and_then(|g| sweep_identities.iter().find(|(id, _)| *id == g).map(|(_, k)| k.clone()));
    let extra_public_keys = extra_sweep_keys(&sweep_identities, primary_key.as_deref());
    Ok(ActiveState {
        next_generation: max_gen.saturating_add(1).max(1),
        active_generation: None,
        legacy_config_pending,
        intent: gens.last().copied().map(|g| LifecycleIntent::Resetting {
            generation: g,
            public_key: primary_key,
            extra_public_keys,
            sweep_generations: gens,
            sweep_identities,
            orphan_only: true,
            sweep_legacy: false,
        }),
        enrolled_public_key: None,
        ..ActiveState::default()
    })
}

fn synthetic_legacy_recovery_state(
    legacy_dir: std::path::PathBuf,
    gens: Vec<u64>,
    max_gen: u64,
    legacy_config_pending: bool,
    sweep_identities: Vec<(u64, String)>,
) -> Result<ActiveState> {
    let legacy_key = match yori_sandbox::identity::load_legacy_dir_identity_for_reset(&legacy_dir) {
        IdentityLoad::Valid(id) => Some(id.public_key),
        IdentityLoad::Corrupt(why) if why.contains("disagrees") => {
            bail!("{why}; inspect legacy identity files before resetting");
        }
        IdentityLoad::Missing | IdentityLoad::Corrupt(_) => None,
    };
    let extra_public_keys = extra_sweep_keys(&sweep_identities, legacy_key.as_deref());
    Ok(ActiveState {
        next_generation: max_gen.max(1).saturating_add(1),
        active_generation: Some(1),
        legacy_dir: Some(legacy_dir),
        legacy_config_pending,
        intent: Some(LifecycleIntent::Resetting {
            generation: 1,
            public_key: legacy_key,
            extra_public_keys,
            sweep_generations: gens,
            sweep_identities,
            orphan_only: false,
            sweep_legacy: false,
        }),
        enrolled_public_key: None,
        ..ActiveState::default()
    })
}

fn extra_sweep_keys(sweep_identities: &[(u64, String)], primary: Option<&str>) -> Vec<String> {
    sweep_identities.iter().map(|(_, k)| k).filter(|k| primary != Some(k.as_str())).cloned().collect()
}
