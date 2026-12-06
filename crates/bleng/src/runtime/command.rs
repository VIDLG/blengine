use std::collections::HashMap;

use bleng_core::{CommandId, ConnectionId};

use super::shared::CompletionObserver;

/// Discriminates the single-slot top-level commands that own no connection or scan session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TopLevelKind {
    DevicesQuery,
    AdoptPlatform,
}

/// Runtime-only route metadata for one registered command.
///
/// The public `CommandId` remains an opaque correlation identity. This route is
/// coordinator-owned metadata used to select the reservation owner without probing
/// every root in sequence. Domain evidence and native retirement remain owned
/// by the selected reservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommandRoute {
    Initialization,
    TopLevel(TopLevelKind),
    ScanStart,
    ScanStop,
    Connection { connection_id: ConnectionId },
}

struct CommandEntry {
    route: CommandRoute,
    completion: Option<CompletionObserver>,
}

/// The reservation coordinator's source of truth for command routing metadata.
#[derive(Default)]
pub(crate) struct CommandDirectory {
    entries: HashMap<CommandId, CommandEntry>,
}

impl CommandDirectory {
    pub(super) fn insert(&mut self, command_id: CommandId, route: CommandRoute) {
        assert!(
            self.entries
                .insert(
                    command_id,
                    CommandEntry {
                        route,
                        completion: None,
                    },
                )
                .is_none(),
            "command ID route was registered twice"
        );
    }

    pub(super) fn route(&self, command_id: CommandId) -> Option<CommandRoute> {
        self.entries.get(&command_id).map(|entry| entry.route)
    }

    pub(super) fn set_completion(&mut self, command_id: CommandId, completion: CompletionObserver) {
        self.entries
            .get_mut(&command_id)
            .expect("completion route must be registered")
            .completion = Some(completion);
    }

    pub(super) fn completion(&self, command_id: CommandId) -> Option<CompletionObserver> {
        self.entries
            .get(&command_id)
            .and_then(|entry| entry.completion.clone())
    }

    pub(super) fn remove_many(&mut self, command_ids: impl IntoIterator<Item = CommandId>) {
        for command_id in command_ids {
            self.entries.remove(&command_id);
        }
    }
}
