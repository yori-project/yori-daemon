//! Orphaned legacy-instance planning, preservation, and recovery verification
//! helpers shared by `reset_state` and `op_state`.

use anyhow::{Result, bail};
use yori_sandbox::{ActiveState, IdentityLoad, LifecycleIntent, SandboxManager};

/// Inspect a non-active legacy v0.2.x sandbox instance on disk when `active`
/// tracks native generations, failing if legacy identity files disagree.
pub(super) fn detect_non_active_legacy_for_reset(
    mgr: &SandboxManager,
    active: &ActiveState,
) -> Result<Option<(std::path::PathBuf, Option<String>)>> {
    if active.legacy_dir.is_some() {
        return Ok(None);
    }
    let Some(legacy_dir) = yori_sandbox::instance::detect_legacy_instance_with_lock(mgr.paths())? else {
        return Ok(None);
    };
    match yori_sandbox::identity::load_legacy_dir_identity_for_reset(&legacy_dir) {
        IdentityLoad::Valid(id) => Ok(Some((legacy_dir, Some(id.public_key)))),
        IdentityLoad::Corrupt(why) if why.contains("disagrees") => {
            bail!("{why}; inspect legacy identity files before resetting")
        }
        IdentityLoad::Missing | IdentityLoad::Corrupt(_) => Ok(Some((legacy_dir, None))),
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
        Ok(Some((_, Some(k)))) => {
            if let Ok(pk) = yori_sandbox::parse_public_key(&k)
                && !preserved_keys.contains(&pk)
            {
                preserved_keys.push(pk);
            }
        }
        Ok(Some((_, None))) | Err(_) => *preserved_has_unidentified = true,
    }
}

/// Verify an interrupted `Resetting { sweep_legacy: Some(target), .. }` intent
/// against its pinned legacy directory and identity on disk.
pub(super) fn verify_legacy_sweep_identity(
    mgr: &SandboxManager,
    active: &ActiveState,
    sweep_legacy: Option<&yori_sandbox::SweptLegacyTarget>,
) -> Result<()> {
    if active.legacy_dir.is_some() {
        return Ok(());
    }
    let Some(target) = sweep_legacy else { return Ok(()) };
    if mgr.paths().legacy_instance_dir().as_deref() != Some(target.dir.as_path()) {
        bail!(
            "swept legacy sandbox directory does not match current YORI_APP_HOME; inspect active.json and run Reset disk again"
        );
    }
    let Some((disk_dir, disk_key)) = detect_non_active_legacy_for_reset(mgr, active)? else {
        return Ok(());
    };
    if disk_dir != target.dir {
        bail!(
            "swept legacy sandbox directory changed since reset started; inspect active.json and run Reset disk again"
        );
    }
    verify_swept_legacy_disk_key(&disk_dir, target.public_key.as_deref(), disk_key.as_deref())
}

fn verify_swept_legacy_disk_key(
    disk_dir: &std::path::Path,
    expected_key: Option<&str>,
    disk_key: Option<&str>,
) -> Result<()> {
    match (expected_key, disk_key) {
        (Some(want), Some(actual)) if want == actual => Ok(()),
        (Some(_), Some(_)) => {
            bail!("legacy sandbox identity changed since reset started; inspect active.json before resetting")
        }
        (None, Some(_)) => {
            bail!(
                "unexpected identified legacy sandbox disk found during reset recovery; inspect active.json before resetting"
            )
        }
        (Some(_), None) if super::op_state::generation_has_disk_data(disk_dir) => {
            bail!(
                "legacy sandbox disk identity is missing or unreadable while disk data still exists; inspect active.json and run Reset disk again"
            )
        }
        (Some(_), None) | (None, None) => Ok(()),
    }
}

/// Planned non-active legacy sweep outcome for `--all-generations` resets.
pub(super) struct LegacySweepPlan {
    pub sweep_legacy: Option<yori_sandbox::SweptLegacyTarget>,
    pub legacy_key: Option<String>,
    pub unidentified: bool,
}

pub(super) fn plan_non_active_legacy_sweep(
    mgr: &SandboxManager,
    active: &ActiveState,
    all_generations: bool,
) -> Result<LegacySweepPlan> {
    if !all_generations {
        return Ok(LegacySweepPlan { sweep_legacy: None, legacy_key: None, unidentified: false });
    }
    if let Some((dir, key)) = detect_non_active_legacy_for_reset(mgr, active)? {
        let unidentified = key.is_none();
        return Ok(LegacySweepPlan {
            sweep_legacy: Some(yori_sandbox::SweptLegacyTarget { dir, public_key: key.clone() }),
            legacy_key: key,
            unidentified,
        });
    }
    let prior = match &active.intent {
        Some(LifecycleIntent::Resetting { sweep_legacy: Some(t), .. })
            if mgr.paths().legacy_instance_dir().as_deref() == Some(t.dir.as_path()) =>
        {
            Some(t.clone())
        }
        _ => None,
    };
    let legacy_key = prior.as_ref().and_then(|t| t.public_key.clone());
    Ok(LegacySweepPlan { sweep_legacy: prior, legacy_key, unidentified: false })
}

/// Deduplicate all sandbox keys to forget during reset recovery, pairing each
/// with whether it is eligible for legacy unclassified-loopback cleanup.
pub(super) fn collect_reset_recovery_keys(
    active: &ActiveState,
    public_key: Option<&str>,
    extra_keys: &[String],
    sweep_legacy_key: Option<&str>,
) -> Vec<(yori_net::PublicKey, bool)> {
    let active_legacy = active
        .legacy_dir
        .is_some()
        .then(|| public_key.or(active.enrolled_public_key.as_deref()))
        .flatten()
        .and_then(|k| yori_sandbox::parse_public_key(k).ok());
    let swept_legacy = sweep_legacy_key.and_then(|k| yori_sandbox::parse_public_key(k).ok());
    let mut keys = std::collections::BTreeSet::new();
    for k in public_key
        .into_iter()
        .chain(extra_keys.iter().map(String::as_str))
        .chain(sweep_legacy_key)
        .chain(active.enrolled_public_key.as_deref())
    {
        keys.insert(k);
    }
    keys.into_iter()
        .filter_map(|k| yori_sandbox::parse_public_key(k).ok())
        .map(|pk| (pk, active_legacy == Some(pk) || swept_legacy == Some(pk)))
        .collect()
}

/// Validated execution targets derived strictly from the accepted persisted
/// reset reservation (never replanning destructive targets from disk).
pub(super) struct ResetExecution {
    pub keys: Vec<(yori_net::PublicKey, bool)>,
    pub expected_wipe: yori_sandbox::ExpectedResetWipe,
}

/// Load and validate the persisted `ResetDisk` reservation for `op_id` against
/// the exact `expected` reservation committed at acceptance time.
/// Fails closed if `active.json` disappeared or was replaced with wider targets.
pub(super) fn execution_from_reserved_reset(
    mgr: &SandboxManager,
    op_id: u64,
    expected: &yori_sandbox::ExpectedResetWipe,
) -> Result<ResetExecution> {
    let active = mgr.inspect_active_state().map_err(|e| {
        anyhow::anyhow!("accepted sandbox reset reservation is unreadable before execution ({e}); retry Reset disk")
    })?;
    verify_reserved_reset_matches(&active, op_id, expected)?;
    match &active.intent {
        Some(LifecycleIntent::Resetting { public_key, extra_public_keys, sweep_legacy, .. }) => {
            let _ = super::op_state::validate_reset_recovery_target(mgr, &active)?;
            let keys = collect_reset_recovery_keys(
                &active,
                public_key.as_deref(),
                extra_public_keys,
                sweep_legacy.as_ref().and_then(|t| t.public_key.as_deref()),
            );
            Ok(ResetExecution { keys, expected_wipe: expected.clone() })
        }
        None if active.active_generation.is_none() => {
            Ok(ResetExecution { keys: Vec::new(), expected_wipe: expected.clone() })
        }
        _ => bail!("sandbox reset reservation intent no longer matches accepted reset; inspect active.json"),
    }
}

fn verify_reserved_reset_matches(
    active: &ActiveState,
    op_id: u64,
    expected: &yori_sandbox::ExpectedResetWipe,
) -> Result<()> {
    if active.active_operation != Some((op_id, yori_sandbox::OperationKind::ResetDisk))
        || expected.operation_id != Some(op_id)
    {
        bail!("accepted sandbox reset reservation changed before execution; refresh and retry Reset disk");
    }
    if expected.active_generation != Some(active.active_generation.unwrap_or(0))
        || expected.active_target.as_ref() != Some(&yori_sandbox::ResetActiveTarget::from_state(active))
        || expected.expected_intent.as_ref() != Some(&active.intent)
    {
        bail!("accepted sandbox reset targets changed before execution; inspect active.json and retry Reset disk");
    }
    Ok(())
}

pub(super) fn check_reset_recovery_scope(active: &ActiveState, orphan_only: bool, generation: u64) -> Result<bool> {
    let active_matches = !orphan_only && active.active_generation == Some(generation);
    let orphan_only_sweep = orphan_only && active.active_generation.is_none();
    if !active_matches && !orphan_only_sweep {
        bail!(reset_generation_conflict_message(orphan_only, generation, active.active_generation));
    }
    Ok(active_matches)
}

/// Verify that `active.legacy_dir` matches the reset intent's pinned target
/// (and fail closed on legacy intents lacking `active_target` when both native
/// and legacy generation directories coexist on disk).
pub(super) fn verify_active_reset_target(
    mgr: &SandboxManager,
    active: &ActiveState,
    generation: u64,
    pinned: Option<&yori_sandbox::ResetActiveTarget>,
) -> Result<()> {
    if let Some(want) = pinned {
        if yori_sandbox::ResetActiveTarget::from_state(active) != *want {
            bail!("sandbox active disk location disagrees with reset intent; inspect active.json before resetting");
        }
        return Ok(());
    }
    let has_native = super::op_state::generation_has_disk_data(&mgr.paths().generation_dir(generation));
    let has_legacy = yori_sandbox::instance::detect_legacy_instance_with_lock(mgr.paths())?.is_some();
    if has_native && has_legacy {
        bail!(
            "ambiguous legacy reset intent without pinned disk location while both native gen-{generation} and legacy sandbox data exist; inspect active.json before resetting"
        );
    }
    Ok(())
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
        next_generation: yori_sandbox::next_generation_floor(max_gen)?,
        active_generation: None,
        legacy_config_pending,
        intent: gens.last().copied().map(|g| LifecycleIntent::Resetting {
            generation: g,
            public_key: primary_key,
            extra_public_keys,
            sweep_generations: gens,
            sweep_identities,
            orphan_only: true,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: Some(yori_sandbox::ResetActiveTarget::Native),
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
    let active_disk_verified = legacy_key.is_some();
    let active_target = Some(yori_sandbox::ResetActiveTarget::Legacy { dir: legacy_dir.clone() });
    Ok(ActiveState {
        next_generation: yori_sandbox::next_generation_floor(max_gen.max(1))?,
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
            sweep_legacy: None,
            active_disk_verified,
            active_target,
        }),
        enrolled_public_key: None,
        ..ActiveState::default()
    })
}

fn extra_sweep_keys(sweep_identities: &[(u64, String)], primary: Option<&str>) -> Vec<String> {
    sweep_identities.iter().map(|(_, k)| k).filter(|k| primary != Some(k.as_str())).cloned().collect()
}

pub(super) fn merge_sweep_generations(active: &ActiveState, orphans: &[u64]) -> Vec<u64> {
    let mut set = std::collections::BTreeSet::new();
    if let Some(LifecycleIntent::Resetting { sweep_generations, .. }) = &active.intent {
        set.extend(sweep_generations.iter().copied());
    }
    set.extend(orphans.iter().copied());
    set.into_iter().collect()
}

pub(super) fn collect_extra_reset_keys(
    mgr: &SandboxManager,
    active: &ActiveState,
    orphans: &[u64],
    primary: Option<&str>,
) -> Vec<String> {
    let mut extra_set = std::collections::BTreeSet::new();
    if let Some(LifecycleIntent::Resetting { public_key, extra_public_keys, .. }) = &active.intent {
        extra_set.extend(public_key.iter().chain(extra_public_keys.iter()).cloned());
    }
    for &gen_id in orphans {
        if let Some(key) = mgr.generation_public_key(gen_id) {
            extra_set.insert(key);
        }
    }
    if let Some(p) = primary {
        extra_set.remove(p);
    }
    extra_set.into_iter().collect()
}

pub(super) fn dedup_parsed_keys(keys: impl IntoIterator<Item = String>) -> Vec<yori_net::PublicKey> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for k in keys {
        if seen.insert(k.clone())
            && let Ok(parsed) = yori_sandbox::parse_public_key(&k)
        {
            out.push(parsed);
        }
    }
    out
}
