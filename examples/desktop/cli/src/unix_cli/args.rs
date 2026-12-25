//! CLI argument types for Unix-only daemon-client subcommands.

use std::path::PathBuf;
use std::time::Duration;

use bleng_wire::{
    CodedPhyOption, ConnectionPriority, DeviceQueryKind, NotificationModeRequest, PhyMask,
    PhyPreference, ScanFilters, WriteType,
};
use clap::{Args, Subcommand, ValueEnum};

use crate::DEFAULT_SCAN_SECS;
use crate::agent::AgentArgs;
use crate::client::PeerSelector;

#[derive(Subcommand)]
pub(crate) enum UnixCommand {
    /// List advertisements as a running daemon reports them (daemon client)
    Discover(DiscoverArgs),
    /// Connect, discover GATT and print the tree (daemon client)
    Gatt(GattArgs),
    /// Connect, read one characteristic, print the value (daemon client)
    Read(ReadArgs),
    /// Connect, write one characteristic (daemon client)
    Write(WriteArgs),
    /// Connect, subscribe and print notifications (daemon client)
    Subscribe(SubscribeArgs),
    /// Query the daemon's device inventory
    Devices(DevicesArgs),
    /// Read the adapter snapshot (daemon client)
    Adapter(AdapterArgs),
    /// Connect and read or write one descriptor (daemon client)
    Descriptor(DescriptorArgs),
    /// Connect and read the connected RSSI (daemon client)
    Rssi(RssiArgs),
    /// Read the link's MTU facts, or request a larger one (daemon client)
    Mtu(MtuArgs),
    /// Read the link's active TX/RX PHY, or request a preferred PHY (daemon client)
    Phy(PhyArgs),
    /// Ask for a connection priority; the answer is acceptance, not the mode
    Priority(PriorityArgs),
    /// Ask the platform to drop its cached GATT database for this link
    RefreshCache(RefreshCacheArgs),
    /// Create a bond (the terminal state comes from the platform)
    Bond(BondArgs),
    /// Remove a bond
    Unbond(UnbondArgs),
    /// Manage the macOS launchd agent that owns the daemon (writes the plist only)
    Agent(AgentArgs),
}

/// Scan a running daemon's radio through the same protocol every other client uses.
///
/// The filters are forwarded to the platform's scan predicate: the daemon (and the
/// backend under it) decides what is reported, so a filtered run is not a truncation
/// of an unfiltered stream.
#[derive(Args)]
pub(crate) struct DiscoverArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    /// Scan duration in seconds
    #[arg(long, default_value_t = DEFAULT_SCAN_SECS)]
    pub(super) timeout: u64,
    /// Require one of these service UUIDs (repeatable; 16/32/128-bit)
    #[arg(long = "service")]
    pub(super) services: Vec<String>,
    /// Require the local name to start with this prefix
    #[arg(long)]
    pub(super) name_prefix: Option<String>,
    /// Require this exact local name
    #[arg(long)]
    pub(super) exact_name: Option<String>,
    /// Require an advertisement RSSI at or above this value (dBm)
    #[arg(long, allow_hyphen_values = true)]
    pub(super) min_rssi: Option<i16>,
    /// Report one device more than once instead of collapsing duplicates
    #[arg(long)]
    pub(super) duplicates: bool,
}

impl DiscoverArgs {
    pub(super) fn filters(&self) -> ScanFilters {
        ScanFilters {
            service_uuids: self.services.clone(),
            name_prefix: self.name_prefix.clone(),
            exact_name: self.exact_name.clone(),
            min_rssi: self.min_rssi,
            allow_duplicates: self.duplicates,
            ..ScanFilters::default()
        }
    }
}

/// Options shared by every command that talks to a running daemon.
#[derive(Args)]
pub(crate) struct ClientArgs {
    /// Unix domain socket of the running daemon
    #[arg(long)]
    pub(super) socket: Option<PathBuf>,
    /// Emit one JSON object per frame
    #[arg(long)]
    pub(super) json: bool,
}

/// How the caller names the peer it wants.
#[derive(Args)]
pub(super) struct PeerArgs {
    /// Peripheral ID from `bleng-desktop discover --json` on the same daemon
    #[arg(long, conflicts_with = "name")]
    pub(super) peripheral: Option<String>,
    /// Local-name substring; scans until one peer matches
    #[arg(long, conflicts_with = "peripheral")]
    pub(super) name: Option<String>,
    /// Scan window used for `--name`, in seconds
    #[arg(long, default_value_t = 10)]
    pub(super) scan_timeout: u64,
    /// Ask for a standing link: connect whenever the peer appears. Android and Apple both
    /// wait for the peer; the development fake refuses with a typed error.
    #[arg(long)]
    pub(super) auto_connect: bool,
}

impl PeerArgs {
    pub(super) fn selector(&self) -> PeerSelector {
        PeerSelector {
            peripheral: self.peripheral.clone(),
            name: self.name.clone(),
            scan_timeout: Duration::from_secs(self.scan_timeout),
        }
    }
}

#[derive(Args)]
pub(crate) struct GattArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
}

#[derive(Args)]
pub(crate) struct ReadArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Characteristic UUID (full text or 16-bit short form)
    pub(super) characteristic: String,
    /// Restrict the lookup to this service UUID
    #[arg(long)]
    pub(super) service: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum WriteKind {
    WithResponse,
    WithoutResponse,
}

impl From<WriteKind> for WriteType {
    fn from(value: WriteKind) -> Self {
        match value {
            WriteKind::WithResponse => Self::WithResponse,
            WriteKind::WithoutResponse => Self::WithoutResponse,
        }
    }
}

#[derive(Args)]
pub(crate) struct WriteArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Characteristic UUID (full text or 16-bit short form)
    pub(super) characteristic: String,
    /// Value as UTF-8 text, or hex when --hex is given
    pub(super) value: String,
    /// Restrict the lookup to this service UUID
    #[arg(long)]
    pub(super) service: Option<String>,
    /// The value is hex bytes instead of UTF-8 text
    #[arg(long)]
    pub(super) hex: bool,
    /// Write type
    #[arg(long, value_enum, default_value_t = WriteKind::WithResponse)]
    pub(super) write_type: WriteKind,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum SubscriptionMode {
    Default,
    Notification,
    Indication,
}

impl From<SubscriptionMode> for NotificationModeRequest {
    fn from(value: SubscriptionMode) -> Self {
        match value {
            SubscriptionMode::Default => Self::PlatformDefault,
            SubscriptionMode::Notification => Self::RequireNotification,
            SubscriptionMode::Indication => Self::RequireIndication,
        }
    }
}

#[derive(Args)]
pub(crate) struct SubscribeArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Characteristic UUID (full text or 16-bit short form)
    pub(super) characteristic: String,
    /// Restrict the lookup to this service UUID
    #[arg(long)]
    pub(super) service: Option<String>,
    /// Requested mode
    #[arg(long, value_enum, default_value_t = SubscriptionMode::Default)]
    pub(super) mode: SubscriptionMode,
    /// Stop after this many notifications
    #[arg(long)]
    pub(super) count: Option<u32>,
    /// Stop after this many seconds (default 5)
    #[arg(long, default_value_t = 5)]
    pub(super) timeout: u64,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum InventoryKind {
    Connected,
    Bonded,
    Companion,
}

impl From<InventoryKind> for DeviceQueryKind {
    fn from(value: InventoryKind) -> Self {
        match value {
            InventoryKind::Connected => Self::Connected,
            InventoryKind::Bonded => Self::Bonded,
            InventoryKind::Companion => Self::Companion,
        }
    }
}

#[derive(Args)]
pub(crate) struct DevicesArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    /// Which inventory to ask for
    #[arg(value_enum, default_value_t = InventoryKind::Connected)]
    pub(super) kind: InventoryKind,
    /// Service UUID the platform must filter on (Apple requires at least one)
    #[arg(long = "service")]
    pub(super) services: Vec<String>,
}

#[derive(Args)]
pub(crate) struct AdapterArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
}

#[derive(Args)]
pub(crate) struct DescriptorArgs {
    #[command(subcommand)]
    pub(super) action: DescriptorAction,
}

#[derive(Subcommand)]
pub(super) enum DescriptorAction {
    /// Connect, discover and read one descriptor (daemon client)
    Read(DescriptorReadArgs),
    /// Connect, discover and write one descriptor (daemon client)
    Write(DescriptorWriteArgs),
}

#[derive(Args)]
pub(super) struct DescriptorReadArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Characteristic UUID that owns the descriptor
    pub(super) characteristic: String,
    /// Descriptor UUID
    pub(super) descriptor: String,
    /// Restrict the characteristic lookup to this service UUID
    #[arg(long)]
    pub(super) service: Option<String>,
}

#[derive(Args)]
pub(super) struct DescriptorWriteArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Characteristic UUID that owns the descriptor
    pub(super) characteristic: String,
    /// Descriptor UUID
    pub(super) descriptor: String,
    /// Value as UTF-8 text, or hex when --hex is given
    pub(super) value: String,
    /// Restrict the characteristic lookup to this service UUID
    #[arg(long)]
    pub(super) service: Option<String>,
    /// The value is hex bytes instead of UTF-8 text
    #[arg(long)]
    pub(super) hex: bool,
}

#[derive(Args)]
pub(crate) struct RssiArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
}

#[derive(Args)]
pub(crate) struct MtuArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Request a larger MTU instead of reading the current facts
    #[arg(long)]
    pub(super) request: Option<u16>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum PhyChoice {
    #[value(name = "1m")]
    Le1m,
    #[value(name = "2m")]
    Le2m,
    #[value(name = "coded-s2")]
    CodedS2,
    #[value(name = "coded-s8")]
    CodedS8,
}

impl From<PhyChoice> for PhyPreference {
    fn from(value: PhyChoice) -> Self {
        match value {
            PhyChoice::Le1m => Self {
                tx: PhyMask::le_1m(),
                rx: PhyMask::le_1m(),
                coded_option: CodedPhyOption::NoPreferred,
            },
            PhyChoice::Le2m => Self::le_2m(),
            PhyChoice::CodedS2 => Self::le_coded(CodedPhyOption::S2),
            PhyChoice::CodedS8 => Self::le_coded(CodedPhyOption::S8),
        }
    }
}

#[derive(Args)]
pub(crate) struct PhyArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Request a preferred PHY instead of reading the active PHY
    #[arg(long, value_enum)]
    pub(super) request: Option<PhyChoice>,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(super) enum PriorityKind {
    Low,
    Balanced,
    High,
}

impl From<PriorityKind> for ConnectionPriority {
    fn from(value: PriorityKind) -> Self {
        match value {
            PriorityKind::Low => Self::LowPower,
            PriorityKind::Balanced => Self::Balanced,
            PriorityKind::High => Self::High,
        }
    }
}

#[derive(Args)]
pub(crate) struct PriorityArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Requested connection priority
    #[arg(value_enum)]
    pub(super) priority: PriorityKind,
}

#[derive(Args)]
pub(crate) struct RefreshCacheArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
}

#[derive(Args)]
pub(crate) struct BondArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
    /// Optional PIN for a legacy pairing flow
    #[arg(long)]
    pub(super) pin: Option<String>,
}

#[derive(Args)]
pub(crate) struct UnbondArgs {
    #[command(flatten)]
    pub(super) client: ClientArgs,
    #[command(flatten)]
    pub(super) peer: PeerArgs,
}
