use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::model::{Payload, SETTINGS_FILE};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum LogicalItem {
    Extensions,
    File(String),
}

impl LogicalItem {
    #[must_use]
    pub fn display_name(&self) -> &str {
        match self {
            Self::Extensions => "extensions",
            Self::File(name) => name,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeSource {
    Local,
    Remote,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConflictKind {
    Diverged,
    LocalSettingsDeletion,
    RemoteSettingsDeletion,
    BothSettingsDeleted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Conflict {
    pub item: LogicalItem,
    pub kind: ConflictKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfirmationKind {
    ApplyLocalDeletion,
    ApplyRemoteDeletion,
    InstallRemoteExtensions(Vec<String>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Confirmation {
    pub item: LogicalItem,
    pub kind: ConfirmationKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MergeAction {
    Unchanged,
    UseLocal,
    UseRemote,
    Conflict,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ItemDecision {
    pub item: LogicalItem,
    pub action: MergeAction,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Approvals {
    #[serde(default)]
    pub local_deletions: BTreeSet<String>,
    #[serde(default)]
    pub remote_deletions: BTreeSet<String>,
    #[serde(default)]
    pub remote_extensions: BTreeSet<String>,
}

/// Explicit user choices for divergent items.
///
/// Keys are logical item names: `settings.json`, optional file names, or
/// `extensions`. Deletion of `settings.json` cannot be resolved this way.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Resolutions {
    #[serde(default)]
    pub local: BTreeSet<String>,
    #[serde(default)]
    pub remote: BTreeSet<String>,
}

impl Resolutions {
    fn action(&self, item: &str) -> Option<MergeAction> {
        if self.local.contains(item) {
            Some(MergeAction::UseLocal)
        } else if self.remote.contains(item) {
            Some(MergeAction::UseRemote)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyncPlan {
    pub decisions: Vec<ItemDecision>,
    pub conflicts: Vec<Conflict>,
    pub confirmations: Vec<Confirmation>,
    pub pending_confirmations: Vec<Confirmation>,
    pub merged: Option<Payload>,
}

impl SyncPlan {
    #[must_use]
    pub fn is_applicable(&self) -> bool {
        self.conflicts.is_empty() && self.pending_confirmations.is_empty() && self.merged.is_some()
    }
}

/// Computes a three-way merge without applying it.
///
/// Any conflict blocks the whole transaction. Confirmations do not affect the
/// computed merge but make [`SyncPlan::is_applicable`] false until approved.
#[must_use]
pub fn plan_sync(
    base: &Payload,
    local: &Payload,
    remote: &Payload,
    approvals: &Approvals,
) -> SyncPlan {
    plan_sync_with_resolutions(base, local, remote, approvals, &Resolutions::default())
}

/// Computes a three-way merge with explicit divergent-item resolutions.
#[must_use]
pub fn plan_sync_with_resolutions(
    base: &Payload,
    local: &Payload,
    remote: &Payload,
    approvals: &Approvals,
    resolutions: &Resolutions,
) -> SyncPlan {
    let mut decisions = Vec::new();
    let mut conflicts = Vec::new();
    let mut confirmations = Vec::new();
    let mut merged = Payload::default();
    let mut merge_possible = true;

    for file in file_names(base, local, remote) {
        let base_value = base.files.get(&file).map(String::as_str);
        let local_value = local.files.get(&file).map(String::as_str);
        let remote_value = remote.files.get(&file).map(String::as_str);

        let is_settings = file == SETTINGS_FILE;
        let deletion_kind = is_settings
            .then(|| settings_deletion_conflict(base_value, local_value, remote_value))
            .flatten();
        let mut action = if is_settings {
            settings_deletion_action(base_value, local_value, remote_value)
                .unwrap_or_else(|| compare_three_way(base_value, local_value, remote_value))
        } else {
            compare_three_way(base_value, local_value, remote_value)
        };
        if action == MergeAction::Conflict
            && deletion_kind.is_none()
            && let Some(resolved) = resolutions.action(&file)
        {
            action = resolved;
        }

        let item = LogicalItem::File(file.clone());
        if action == MergeAction::Conflict {
            conflicts.push(Conflict {
                item: item.clone(),
                kind: deletion_kind.unwrap_or(ConflictKind::Diverged),
            });
            merge_possible = false;
            decisions.push(ItemDecision {
                item,
                action: MergeAction::Conflict,
            });
            continue;
        }

        match action {
            MergeAction::UseLocal => {
                if local_value.is_none() && base_value.is_some() {
                    confirmations.push(Confirmation {
                        item: item.clone(),
                        kind: ConfirmationKind::ApplyLocalDeletion,
                    });
                }
                if let Some(value) = local_value {
                    merged.files.insert(file.clone(), value.to_owned());
                }
            }
            MergeAction::UseRemote => {
                if remote_value.is_none() && base_value.is_some() {
                    confirmations.push(Confirmation {
                        item: item.clone(),
                        kind: ConfirmationKind::ApplyRemoteDeletion,
                    });
                }
                if let Some(value) = remote_value {
                    merged.files.insert(file.clone(), value.to_owned());
                }
            }
            MergeAction::Unchanged => {
                if let Some(value) = local_value.or(remote_value) {
                    merged.files.insert(file.clone(), value.to_owned());
                }
            }
            MergeAction::Conflict => {
                merge_possible = false;
            }
        }

        decisions.push(ItemDecision { item, action });
    }

    let base_extensions = extension_hash(base);
    let local_extensions = extension_hash(local);
    let remote_extensions = extension_hash(remote);
    let mut extension_action = compare_three_way(
        base_extensions.as_deref(),
        local_extensions.as_deref(),
        remote_extensions.as_deref(),
    );
    if extension_action == MergeAction::Conflict
        && let Some(resolved) = resolutions.action("extensions")
    {
        extension_action = resolved;
    }
    let extension_item = LogicalItem::Extensions;
    match extension_action {
        MergeAction::UseLocal => {
            merged.extensions = local.extensions.clone();
        }
        MergeAction::UseRemote => {
            let mut newly_enabled: Vec<String> = remote
                .extensions
                .iter()
                .filter(|(id, enabled)| {
                    **enabled && local.extensions.get(*id).copied() != Some(true)
                })
                .map(|(id, _)| id.clone())
                .collect();
            newly_enabled.sort();
            if !newly_enabled.is_empty() {
                confirmations.push(Confirmation {
                    item: extension_item.clone(),
                    kind: ConfirmationKind::InstallRemoteExtensions(newly_enabled),
                });
            }
            merged.extensions = remote.extensions.clone();
        }
        MergeAction::Unchanged => {
            merged.extensions = local.extensions.clone();
        }
        MergeAction::Conflict => {
            conflicts.push(Conflict {
                item: extension_item.clone(),
                kind: ConflictKind::Diverged,
            });
            merge_possible = false;
        }
    }
    decisions.push(ItemDecision {
        item: extension_item,
        action: extension_action,
    });

    let pending_confirmations = confirmations
        .iter()
        .filter(|confirmation| !is_approved(confirmation, approvals))
        .cloned()
        .collect();

    SyncPlan {
        decisions,
        conflicts,
        confirmations,
        pending_confirmations,
        merged: merge_possible.then_some(merged),
    }
}

fn is_approved(confirmation: &Confirmation, approvals: &Approvals) -> bool {
    match (&confirmation.item, &confirmation.kind) {
        (LogicalItem::File(file), ConfirmationKind::ApplyLocalDeletion) => {
            approvals.local_deletions.contains(file)
        }
        (LogicalItem::File(file), ConfirmationKind::ApplyRemoteDeletion) => {
            approvals.remote_deletions.contains(file)
        }
        (LogicalItem::Extensions, ConfirmationKind::InstallRemoteExtensions(ids)) => ids
            .iter()
            .all(|id| approvals.remote_extensions.contains(id)),
        (LogicalItem::File(_), ConfirmationKind::InstallRemoteExtensions(_))
        | (
            LogicalItem::Extensions,
            ConfirmationKind::ApplyLocalDeletion | ConfirmationKind::ApplyRemoteDeletion,
        ) => false,
    }
}

fn settings_deletion_conflict(
    base: Option<&str>,
    local: Option<&str>,
    remote: Option<&str>,
) -> Option<ConflictKind> {
    if base.is_some() && local.is_none() && remote.is_none() {
        return Some(ConflictKind::BothSettingsDeleted);
    }
    if base.is_some() && local.is_none() {
        return Some(ConflictKind::LocalSettingsDeletion);
    }
    if base.is_some() && remote.is_none() {
        return Some(ConflictKind::RemoteSettingsDeletion);
    }
    None
}

fn settings_deletion_action(
    base: Option<&str>,
    local: Option<&str>,
    remote: Option<&str>,
) -> Option<MergeAction> {
    if base.is_some() && (local.is_none() || remote.is_none()) {
        Some(MergeAction::Conflict)
    } else {
        None
    }
}

fn file_names(base: &Payload, local: &Payload, remote: &Payload) -> BTreeSet<String> {
    base.files
        .keys()
        .chain(local.files.keys())
        .chain(remote.files.keys())
        .cloned()
        .collect()
}

fn compare_three_way(base: Option<&str>, local: Option<&str>, remote: Option<&str>) -> MergeAction {
    if local == remote {
        return MergeAction::Unchanged;
    }
    if local == base {
        return MergeAction::UseRemote;
    }
    if remote == base {
        return MergeAction::UseLocal;
    }
    MergeAction::Conflict
}

fn extension_hash(payload: &Payload) -> Option<String> {
    if payload.extensions.is_empty() {
        return None;
    }
    serde_json::to_string(&payload.extensions).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::BTreeMap;

    use super::*;
    use crate::model::{SETTINGS_FILE, Snapshot};

    fn payload(settings: Option<&str>, extensions: &[(&str, bool)]) -> Payload {
        Payload {
            files: settings
                .map(|settings| BTreeMap::from([(SETTINGS_FILE.to_owned(), settings.to_owned())]))
                .unwrap_or_default(),
            extensions: extensions
                .iter()
                .map(|(id, enabled)| ((*id).to_owned(), *enabled))
                .collect(),
        }
    }

    #[test]
    fn local_change_uses_local() {
        let base = payload(Some("{\"a\":1}"), &[("csharp", true)]);
        let local = payload(Some("{\"a\":2}"), &[("csharp", true)]);
        let remote = base.clone();
        let plan = plan_sync(&base, &local, &remote, &Approvals::default());
        assert!(plan.is_applicable());
        assert_eq!(plan.merged.unwrap(), local);
    }

    #[test]
    fn remote_change_uses_remote() {
        let base = payload(Some("{\"a\":1}"), &[("csharp", true)]);
        let local = base.clone();
        let remote = payload(Some("{\"a\":2}"), &[("csharp", true)]);
        let plan = plan_sync(&base, &local, &remote, &Approvals::default());
        assert!(plan.is_applicable());
        assert_eq!(plan.merged.unwrap(), remote);
    }

    #[test]
    fn same_independent_change_converges() {
        let base = payload(Some("{\"a\":1}"), &[]);
        let changed = payload(Some("{\"a\":2}"), &[]);
        let plan = plan_sync(&base, &changed, &changed, &Approvals::default());
        assert!(plan.is_applicable());
    }

    #[test]
    fn divergent_settings_conflict() {
        let base = payload(Some("{\"a\":1}"), &[]);
        let local = payload(Some("{\"a\":2}"), &[]);
        let remote = payload(Some("{\"a\":3}"), &[]);
        let plan = plan_sync(&base, &local, &remote, &Approvals::default());
        assert!(!plan.is_applicable());
        assert_eq!(plan.conflicts[0].kind, ConflictKind::Diverged);
    }

    #[test]
    fn divergent_settings_can_be_resolved_explicitly() {
        let base = payload(Some("{\"a\":1}"), &[]);
        let local = payload(Some("{\"a\":2}"), &[]);
        let remote = payload(Some("{\"a\":3}"), &[]);
        let local_choice = Resolutions {
            local: BTreeSet::from([SETTINGS_FILE.to_owned()]),
            remote: BTreeSet::new(),
        };
        let plan = plan_sync_with_resolutions(
            &base,
            &local,
            &remote,
            &Approvals::default(),
            &local_choice,
        );
        assert!(plan.is_applicable());
        assert_eq!(plan.merged.unwrap(), local);

        let remote_choice = Resolutions {
            local: BTreeSet::new(),
            remote: BTreeSet::from([SETTINGS_FILE.to_owned()]),
        };
        let plan = plan_sync_with_resolutions(
            &base,
            &local,
            &remote,
            &Approvals::default(),
            &remote_choice,
        );
        assert!(plan.is_applicable());
        assert_eq!(plan.merged.unwrap(), remote);
    }

    #[test]
    fn settings_deletion_cannot_be_resolved_as_divergence() {
        let base = payload(Some("{\"a\":1}"), &[]);
        let local = payload(None, &[]);
        let remote = base.clone();
        let choice = Resolutions {
            local: BTreeSet::from([SETTINGS_FILE.to_owned()]),
            remote: BTreeSet::new(),
        };
        let plan =
            plan_sync_with_resolutions(&base, &local, &remote, &Approvals::default(), &choice);
        assert!(!plan.is_applicable());
        assert_eq!(plan.conflicts[0].kind, ConflictKind::LocalSettingsDeletion);
    }

    #[test]
    fn divergent_extensions_can_be_resolved_explicitly() {
        let base = payload(Some("{\"a\":1}"), &[("csharp", true)]);
        let local = payload(Some("{\"a\":1}"), &[("csharp", false)]);
        let remote = payload(Some("{\"a\":1}"), &[("csharp", true), ("vue", true)]);
        let choices = Resolutions {
            local: BTreeSet::from(["extensions".to_owned()]),
            remote: BTreeSet::new(),
        };
        let plan =
            plan_sync_with_resolutions(&base, &local, &remote, &Approvals::default(), &choices);
        assert!(plan.is_applicable());
        assert_eq!(
            plan.merged.unwrap().extensions,
            BTreeMap::from([("csharp".to_owned(), false)])
        );
    }

    #[test]
    fn local_settings_deletion_blocks_sync() {
        let base = payload(Some("{\"a\":1}"), &[]);
        let local = payload(None, &[]);
        let remote = base.clone();
        let plan = plan_sync(&base, &local, &remote, &Approvals::default());
        assert_eq!(plan.conflicts[0].kind, ConflictKind::LocalSettingsDeletion);
    }

    #[test]
    fn remote_settings_deletion_blocks_sync() {
        let base = payload(Some("{\"a\":1}"), &[]);
        let local = base.clone();
        let remote = payload(None, &[]);
        let plan = plan_sync(&base, &local, &remote, &Approvals::default());
        assert_eq!(plan.conflicts[0].kind, ConflictKind::RemoteSettingsDeletion);
    }

    #[test]
    fn optional_deletion_needs_confirmation() {
        let base = Payload {
            files: BTreeMap::from([
                (SETTINGS_FILE.to_owned(), "{\"a\":1}".to_owned()),
                ("keymap.json".to_owned(), "{}".to_owned()),
            ]),
            extensions: BTreeMap::new(),
        };
        let local = Payload {
            files: BTreeMap::from([(SETTINGS_FILE.to_owned(), "{\"a\":1}".to_owned())]),
            extensions: BTreeMap::new(),
        };
        let remote = base.clone();
        let plan = plan_sync(&base, &local, &remote, &Approvals::default());
        assert!(!plan.is_applicable());
        assert_eq!(plan.pending_confirmations.len(), 1);

        let approved = Approvals {
            local_deletions: BTreeSet::from(["keymap.json".to_owned()]),
            ..Approvals::default()
        };
        let plan = plan_sync(&base, &local, &remote, &approved);
        assert!(plan.is_applicable());
        assert!(!plan.merged.unwrap().files.contains_key("keymap.json"));
    }

    #[test]
    fn new_remote_extension_needs_confirmation() {
        let base = payload(Some("{\"a\":1}"), &[("csharp", true)]);
        let local = base.clone();
        let remote = payload(Some("{\"a\":1}"), &[("csharp", true), ("vue", true)]);
        let plan = plan_sync(&base, &local, &remote, &Approvals::default());
        assert!(!plan.is_applicable());
        assert!(matches!(
            plan.pending_confirmations[0].kind,
            ConfirmationKind::InstallRemoteExtensions(ref ids) if ids == &vec!["vue".to_owned()]
        ));

        let approved = Approvals {
            remote_extensions: BTreeSet::from(["vue".to_owned()]),
            ..Approvals::default()
        };
        let plan = plan_sync(&base, &local, &remote, &approved);
        assert!(plan.is_applicable());
    }

    #[test]
    fn disjoint_file_changes_merge() {
        let base = Payload {
            files: BTreeMap::from([
                (SETTINGS_FILE.to_owned(), "{\"a\":1}".to_owned()),
                ("keymap.json".to_owned(), "{\"k\":1}".to_owned()),
            ]),
            extensions: BTreeMap::new(),
        };
        let local = Payload {
            files: BTreeMap::from([
                (SETTINGS_FILE.to_owned(), "{\"a\":2}".to_owned()),
                ("keymap.json".to_owned(), "{\"k\":1}".to_owned()),
            ]),
            extensions: BTreeMap::new(),
        };
        let remote = Payload {
            files: BTreeMap::from([
                (SETTINGS_FILE.to_owned(), "{\"a\":1}".to_owned()),
                ("keymap.json".to_owned(), "{\"k\":2}".to_owned()),
            ]),
            extensions: BTreeMap::new(),
        };
        let plan = plan_sync(&base, &local, &remote, &Approvals::default());
        assert!(plan.is_applicable());
        let merged = plan.merged.unwrap();
        assert_eq!(merged.files.get(SETTINGS_FILE).unwrap(), "{\"a\":2}");
        assert_eq!(merged.files.get("keymap.json").unwrap(), "{\"k\":2}");
    }

    #[test]
    fn snapshot_payload_roundtrip_supports_planning() {
        let snapshot = Snapshot::from_payload(
            "device-a",
            None,
            &payload(Some("{\"a\":1}"), &[("csharp", true)]),
        )
        .unwrap();
        let current = snapshot.to_payload();
        let plan = plan_sync(&current, &current, &current, &Approvals::default());
        assert!(plan.is_applicable());
    }
}
