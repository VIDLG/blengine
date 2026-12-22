use bleng_core::{BleCommand, BleEvent, CommandDispatchError};

pub type RecordedCommand = BleCommand;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandKind {
    Initialize,
    QueryDevices,
    AdoptPlatform,
    StartScan,
    StopScan,
    Connect,
    Disconnect,
    DiscoverGatt,
    ReadCharacteristic,
    WriteCharacteristic,
    ReadDescriptor,
    WriteDescriptor,
    SetNotifications,
    ReadRssi,
    Mtu,
    Phy,
    SetConnectionPriority,
    CreateBond,
    RemoveBond,
    RefreshGattCache,
}

impl CommandKind {
    pub fn of(command: &RecordedCommand) -> Self {
        match command {
            BleCommand::Initialize(_) => Self::Initialize,
            BleCommand::QueryDevices(_) => Self::QueryDevices,
            BleCommand::AdoptPlatform(_) => Self::AdoptPlatform,
            BleCommand::StartScan(_) => Self::StartScan,
            BleCommand::StopScan(_) => Self::StopScan,
            BleCommand::Connect(_) => Self::Connect,
            BleCommand::Disconnect(_) => Self::Disconnect,
            BleCommand::DiscoverGatt(_) => Self::DiscoverGatt,
            BleCommand::ReadCharacteristic(_) => Self::ReadCharacteristic,
            BleCommand::WriteCharacteristic(_) => Self::WriteCharacteristic,
            BleCommand::SetNotifications(_) => Self::SetNotifications,
            BleCommand::ReadRssi(_) => Self::ReadRssi,
            BleCommand::Mtu(_) => Self::Mtu,
            BleCommand::Phy(_) => Self::Phy,
            BleCommand::SetConnectionPriority(_) => Self::SetConnectionPriority,
            BleCommand::CreateBond(_) => Self::CreateBond,
            BleCommand::RemoveBond(_) => Self::RemoveBond,
            BleCommand::RefreshGattCache(_) => Self::RefreshGattCache,
            BleCommand::ReadDescriptor(_) => Self::ReadDescriptor,
            BleCommand::WriteDescriptor(_) => Self::WriteDescriptor,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ScenarioDispatch {
    Accept,
    Reject(CommandDispatchError),
    EmitBeforeReturn(Vec<BleEvent>),
    EmitBeforeReject {
        events: Vec<BleEvent>,
        error: CommandDispatchError,
    },
}

#[derive(Clone, Debug)]
pub struct EventScenario {
    pub(crate) expected_command: RecordedCommand,
    pub(crate) dispatch: ScenarioDispatch,
    pub(crate) after_return: Vec<BleEvent>,
}

impl EventScenario {
    pub fn accept(expected_command: RecordedCommand) -> Self {
        Self {
            expected_command,
            dispatch: ScenarioDispatch::Accept,
            after_return: Vec::new(),
        }
    }

    pub fn complete(expected_command: RecordedCommand, events: Vec<BleEvent>) -> Self {
        Self {
            expected_command,
            dispatch: ScenarioDispatch::Accept,
            after_return: events,
        }
    }

    pub fn reject(expected_command: RecordedCommand, error: CommandDispatchError) -> Self {
        Self {
            expected_command,
            dispatch: ScenarioDispatch::Reject(error),
            after_return: Vec::new(),
        }
    }

    pub fn emit_before_return(expected_command: RecordedCommand, events: Vec<BleEvent>) -> Self {
        Self {
            expected_command,
            dispatch: ScenarioDispatch::EmitBeforeReturn(events),
            after_return: Vec::new(),
        }
    }

    pub fn emit_before_reject(
        expected_command: RecordedCommand,
        events: Vec<BleEvent>,
        error: CommandDispatchError,
    ) -> Self {
        Self {
            expected_command,
            dispatch: ScenarioDispatch::EmitBeforeReject { events, error },
            after_return: Vec::new(),
        }
    }
}
