//! Desktop views over Kagami's shared, persistent managed workspace.

mod accounts;
mod block_view;
mod brand;
mod chrome;
mod develop;
mod endpoints;
mod home;
mod inspect;
mod jump;
mod ledger;
mod logs;
mod preferences;
mod project;
mod prompt;
mod proofs;
#[cfg(test)]
mod responsiveness_tests;
mod theme;
mod updates;
mod viz;
mod widgets;

use eframe::egui;
use iroha_data_model::prelude::Quantity;
use mochi_core::{
    ManagedBlockStream, ManagedEventStream, StatePage, StateQueryKind, TransactionPreview,
    developer::{
        ContractInput, DEFAULT_LOCALNET_STARTUP_TIMEOUT, DeveloperWorkspace,
        GeneratedPublishAction, GeneratedPublishOutcome, ManagedAttachmentPhase,
        ManagedAttachmentStatus, ManagedContext, ManagedDataspaceStatus, ManagedNetwork,
        ManagedPhase, ManagedStatus, ManagedValidatorStatus, PreparedLocalnet, SavedDeployment,
        SubmissionOutcome,
    },
    proofs::{NativeRunner, ProofRunner, is_kotodama_source, is_proof_report},
    run_state_query,
};
use std::{
    collections::VecDeque,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};
use tokio_stream::{
    Stream,
    wrappers::{BroadcastStream, errors::BroadcastStreamRecvError},
};
use updates::UiSender;
use widgets::icon;

const STATUS_INTERVAL: Duration = Duration::from_secs(5);
const ATTACHMENT_INTERVAL: Duration = Duration::from_secs(1);
const LEDGER_INTERVAL: Duration = Duration::from_secs(2);
const UPDATES_PER_FRAME: usize = 64;

/// Launch the desktop with an explicit localnet startup budget and workspace directory.
pub fn run(workspace: PathBuf, localnet_startup_timeout: Duration) -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Mochi")
        .with_inner_size([1280.0, 840.0])
        .with_min_inner_size([920.0, 620.0]);
    if let Some(icon) = brand::window_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    eframe::run_native(
        "Mochi",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |creation| {
            Ok(Box::new(Desktop::new(
                creation,
                workspace,
                localnet_startup_timeout,
            )))
        }),
    )
}

type UiResult<T> = Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Home,
    Accounts,
    Transactions,
    Blocks,
    Activity,
    State,
    Composer,
    Contracts,
    Proofs,
    Packages,
    Endpoints,
    Logs,
}
impl View {
    const ALL: [Self; 12] = [
        Self::Home,
        Self::Contracts,
        Self::Proofs,
        Self::Packages,
        Self::Accounts,
        Self::Composer,
        Self::Blocks,
        Self::Transactions,
        Self::Activity,
        Self::State,
        Self::Endpoints,
        Self::Logs,
    ];

    fn section(self) -> Option<&'static str> {
        match self {
            Self::Home => None,
            Self::Contracts | Self::Proofs | Self::Packages => Some("Build"),
            Self::Accounts | Self::Composer => Some("Interact"),
            Self::Blocks | Self::Transactions | Self::Activity | Self::State => Some("Explore"),
            Self::Endpoints | Self::Logs => Some("Network"),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Accounts => "Accounts",
            Self::Blocks => "Blocks",
            Self::Activity => "Activity",
            Self::State => "State",
            Self::Composer => "Compose",
            Self::Transactions => "Transactions",
            Self::Contracts => "Contracts",
            Self::Proofs => "Proofs",
            Self::Packages => "Packages",
            Self::Endpoints => "Endpoints",
            Self::Logs => "Logs",
        }
    }
}

struct Selection {
    network: ManagedNetwork,
    phase: ManagedPhase,
    running: usize,
    /// Per-validator process observations from the same status as `running`.
    validators: Vec<ManagedValidatorStatus>,
    failure: Option<String>,
    attachment: UiResult<Option<ManagedAttachmentStatus>>,
}

fn load_selection(workspace: &DeveloperWorkspace, name: Option<&str>) -> UiResult<Selection> {
    let network = workspace.network(name).map_err(|e| e.to_string())?;
    load_network_selection(workspace, network)
}

fn load_context_selection(
    workspace: &DeveloperWorkspace,
    expected: &ManagedContext,
) -> UiResult<Selection> {
    let network = workspace
        .network(Some(&expected.name))
        .map_err(|e| e.to_string())?;
    if &network.prepared().context != expected {
        return Err("Selected network was replaced; select it again.".into());
    }
    load_network_selection(workspace, network)
}

// Refresh the captured authority. Resolving its name again could silently adopt a generation
// that Kagami reset and recreated while the desktop remained open.
fn load_network_selection(
    workspace: &DeveloperWorkspace,
    network: ManagedNetwork,
) -> UiResult<Selection> {
    network.validate().map_err(|e| e.to_string())?;
    let status = workspace
        .status(&network.prepared().context.name)
        .map_err(|e| e.to_string())?;
    // Global localnets have no parent. Asking for their attachment would
    // authenticate the same supervisor and check signed genesis a second time.
    let context = &network.prepared().context;
    let attachment = if context.dataspace_id == 0 {
        Ok(None)
    } else {
        workspace
            .dataspace_status(&context.name)
            .map_err(|e| e.to_string())
    };
    validate_selection_observation(&network.prepared().context, &status, &attachment)?;
    // Include failed parent observations: they may not conceal a replaced local generation.
    network.validate().map_err(|e| e.to_string())?;
    Ok(Selection {
        network,
        phase: status.phase,
        running: status.running_peers,
        validators: status.validators,
        failure: status.failure,
        attachment: attachment.map(|status| status.map(|status| status.attachment)),
    })
}

fn validate_selection_observation(
    expected: &ManagedContext,
    status: &ManagedStatus,
    attachment: &UiResult<Option<ManagedDataspaceStatus>>,
) -> UiResult<()> {
    if &status.context != expected
        || attachment
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .is_some_and(|status| &status.local.context != expected)
    {
        return Err("Selected network was replaced; select it again.".into());
    }
    Ok(())
}

// Even a queued success may update only the generation that is still displayed. An explicit
// Selected completion intentionally bypasses this automatic-observation admission.
fn validate_retained_selection(
    current: Option<&PreparedLocalnet>,
    observed: &PreparedLocalnet,
) -> UiResult<()> {
    if current.is_none_or(|current| current != observed) {
        return Err("Selected network was replaced; select it again.".into());
    }
    Ok(())
}

struct Opened {
    workspace: DeveloperWorkspace,
    names: Vec<String>,
    selected: UiResult<Option<Selection>>,
    profiles: UiResult<Vec<String>>,
}

fn open_workspace(path: PathBuf, localnet_startup_timeout: Duration) -> UiResult<Opened> {
    let workspace = DeveloperWorkspace::open(&path)
        .and_then(|workspace| workspace.with_localnet_startup_timeout(localnet_startup_timeout))
        .map_err(|e| e.to_string())?;
    inspect_workspace(workspace)
}

fn inspect_workspace(workspace: DeveloperWorkspace) -> UiResult<Opened> {
    inspect_workspace_with_selection(workspace, |workspace| {
        workspace
            .selected_name()
            .map_err(|e| e.to_string())
            .and_then(|name| {
                name.map(|name| load_selection(workspace, Some(&name)))
                    .transpose()
            })
    })
}

// Automatic completion observes only the action's captured authority. If failure preceded
// target capture, expose retained names for explicit selection without adopting a current name.
fn inspect_workspace_selection(
    workspace: DeveloperWorkspace,
    captured: Option<ManagedNetwork>,
) -> UiResult<Opened> {
    inspect_workspace_with_selection(workspace, |workspace| {
        captured
            .map(|network| load_network_selection(workspace, network))
            .transpose()
    })
}

fn inspect_workspace_with_selection(
    workspace: DeveloperWorkspace,
    observe: impl FnOnce(&DeveloperWorkspace) -> UiResult<Option<Selection>>,
) -> UiResult<Opened> {
    let profiles = workspace.network_profiles().map_err(|e| e.to_string());
    let names = workspace
        .contexts()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|c| c.name)
        .collect::<Vec<_>>();
    let selected = observe(&workspace);
    Ok(Opened {
        workspace,
        names,
        selected,
        profiles,
    })
}

enum Message {
    Opened(UiResult<Opened>),
    Selected(UiResult<Selection>),
    SelectionObserved(UiResult<Selection>),
    LocalnetStarted {
        result: UiResult<Selection>,
        names: UiResult<Vec<String>>,
    },
    Reset(UiResult<Vec<String>>),
    Ledger(UiResult<accounts::LedgerSnapshot>),
    State(UiResult<StatePage>),
    /// A block read on demand for the drill-down, with its received frame length.
    Block {
        height: u64,
        result: UiResult<(std::sync::Arc<iroha_data_model::block::SignedBlock>, usize)>,
    },
    Logs(UiResult<String>),
    /// A background read of the followed log, from the generation `prepared` names.
    LogTail {
        prepared: PreparedLocalnet,
        source: Option<usize>,
        result: UiResult<String>,
    },
    /// Contract inputs found below the opened project.
    ProjectContracts {
        root: PathBuf,
        found: Vec<PathBuf>,
    },
    Connection {
        peer: usize,
        result: UiResult<u64>,
    },
    /// A transaction signed with quoted fee limits; quick actions also carry their drafts.
    Previewed {
        revision: u64,
        result: UiResult<TransactionPreview>,
        drafts: Option<String>,
    },
    /// The reviewed transaction's single submission settled, or its outcome stayed unknown.
    Submitted {
        revision: u64,
        hash: String,
        result: UiResult<SubmissionOutcome>,
    },
    Review {
        summary: Vec<String>,
        evidence: String,
        decision: Sender<bool>,
    },
    Progress(String),
    StreamsOpened {
        request: u64,
        streams: UiResult<(ManagedBlockStream, ManagedEventStream)>,
    },
    Deployed {
        /// The deployed contract, ready to call; absent when deployment failed.
        prefill: Option<CallPrefill>,
        result: UiResult<String>,
        refreshed: UiResult<Opened>,
    },
    ContractLoaded(UiResult<develop::ContractInspection>),
    CallInspected(UiResult<mochi_core::developer::CallRecovery>),
    ContractResult(Box<develop::Invocation>),
    SavedDeployments(UiResult<Vec<SavedDeployment>>),
    Published {
        result: UiResult<PublicationOutput>,
        refreshed: UiResult<Opened>,
    },
    Attached {
        result: UiResult<String>,
        refreshed: UiResult<Opened>,
    },
    AttachmentObserved {
        name: String,
        result: UiResult<Option<ManagedDataspaceStatus>>,
    },
    /// Every validator's newest block, read from the generation `prepared` names.
    BlockTips {
        prepared: PreparedLocalnet,
        tips: UiResult<Vec<home::TipObservation>>,
    },
}

/// The call card's fields after a deployment: the alias and any initialization hook to run.
struct CallPrefill {
    alias: String,
    deployment_hash: String,
    entrypoint: Option<String>,
    arguments: Option<String>,
}

struct Review {
    /// What will be deployed, where, and the most it can cost.
    summary: Vec<String>,
    /// The exact preflight as canonical JSON, shown on request.
    evidence: String,
    decision: Sender<bool>,
}

struct LocalnetDialog {
    name: String,
}

enum LocalnetDialogAction {
    Cancel,
    Start(String),
}

impl LocalnetDialog {
    fn new(names: &[String]) -> Self {
        let mut name = "local".to_owned();
        let mut suffix = 2;
        while names.contains(&name) {
            name = format!("local-{suffix}");
            suffix += 1;
        }
        Self { name }
    }

    fn show(
        &mut self,
        context: &egui::Context,
        names: &[String],
        busy: bool,
    ) -> Option<LocalnetDialogAction> {
        let palette = theme::palette(context);
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::unique("new-localnet")).show(context, |ui| {
            ui.set_width(440.0);
            widgets::card_title(ui, icon::NEW, "New localnet");
            ui.add_space(4.0);
            widgets::hint(
                ui,
                "Create four local validators and a funded account. No configuration files needed.",
            );
            widgets::hint(
                ui,
                "Your current environment stays available. The new localnet becomes selected when ready.",
            );
            ui.add_space(6.0);
            let submitted = dialog_field(ui, "Name", &mut self.name);
            let name = self.name.trim();
            let exists = names.iter().any(|existing| existing == name);
            if exists {
                widgets::banner(
                    ui,
                    widgets::Tone::Warning,
                    "This name already exists. Choose it from the environment menu to resume it.",
                    false,
                );
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    action = Some(LocalnetDialogAction::Cancel);
                }
                let allowed = !busy && !name.is_empty() && !exists;
                if ui
                    .add_enabled(allowed, widgets::primary_button(palette, "Create localnet"))
                    .clicked()
                    || (submitted && allowed)
                {
                    action = Some(LocalnetDialogAction::Start(name.to_owned()));
                }
            });
        });
        if action.is_none() && modal.should_close() {
            action = Some(LocalnetDialogAction::Cancel);
        }
        action
    }
}

/// The one text field of a dialog: it takes the keyboard when the dialog opens, and the
/// result says whether Enter submitted it.
fn dialog_field(ui: &mut egui::Ui, label: &str, value: &mut String) -> bool {
    let field = widgets::text_field(ui, label, "", value);
    let submitted = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    if !submitted && ui.memory(|memory| memory.focused().is_none()) {
        field.request_focus();
    }
    submitted
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PublicationAction {
    Begin,
    Resume,
    Recover,
}

struct PublicationForm {
    manifest: String,
    package: String,
    detach: bool,
    operation_id: String,
}

impl Default for PublicationForm {
    fn default() -> Self {
        Self {
            manifest: ".".into(),
            package: String::new(),
            detach: false,
            operation_id: String::new(),
        }
    }
}

impl PublicationForm {
    fn action(&self, action: PublicationAction) -> UiResult<GeneratedPublishAction> {
        match action {
            PublicationAction::Begin => Ok(GeneratedPublishAction::Begin {
                package: optional_selector(&self.package)
                    .map(|value| value.parse())
                    .transpose()
                    .map_err(|error| format!("Invalid package selector: {error}"))?,
                detach: self.detach,
            }),
            PublicationAction::Resume | PublicationAction::Recover => {
                let operation_id = self
                    .operation_id
                    .trim()
                    .parse()
                    .map_err(|error| format!("Invalid publication operation ID: {error}"))?;
                Ok(if action == PublicationAction::Resume {
                    GeneratedPublishAction::Resume { operation_id }
                } else {
                    GeneratedPublishAction::Recover { operation_id }
                })
            }
        }
    }
}

// Presentation only. The canonical outcome owns all publication status and diagnostics.
struct PublicationOutput {
    exit_code: i32,
    stdout: String,
    stderr: String,
}

impl PublicationOutput {
    fn from_outcome(outcome: GeneratedPublishOutcome) -> UiResult<Self> {
        let rendered = outcome
            .render(Default::default())
            .map_err(|error| error.to_string())?;
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        rendered
            .write_to(&mut stdout, &mut stderr)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            exit_code: rendered.exit_code(),
            stdout: String::from_utf8(stdout).map_err(|error| error.to_string())?,
            stderr: String::from_utf8(stderr).map_err(|error| error.to_string())?,
        })
    }
}

/// Pending input only. Active paths always come from the opened DeveloperWorkspace.
/// Rendering a non-Unicode path must not select its lossy Unicode counterpart.
struct WorkspacePath {
    native: PathBuf,
    text: String,
    open_error: Option<String>,
}

impl WorkspacePath {
    fn new(path: PathBuf) -> Self {
        Self {
            text: path.to_string_lossy().into_owned(),
            native: path,
            open_error: None,
        }
    }

    fn show(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let response = ui.add(egui::TextEdit::singleline(&mut self.text).desired_width(320.0));
        if response.changed() {
            // A deliberate edit selects the typed path. An untouched display retains the
            // exact original native argument, including bytes Unicode cannot represent.
            self.native = PathBuf::from(&self.text);
            self.open_error = None;
        }
        response
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ObservationKind {
    Selection,
    Ledger,
}

struct Desktop {
    runtime: Option<tokio::runtime::Runtime>,
    sender: UiSender,
    /// A read-only refresh can be superseded immediately by a user action.
    observation: Option<(ObservationKind, Receiver<(u64, Message)>)>,
    receiver: Receiver<(u64, Message)>,
    epoch: u64,
    busy: bool,
    /// Presentation only: the pending task was started by the developer, not by polling.
    foreground: bool,
    /// Presentation only: when the pending task started, for its elapsed-time label.
    busy_since: Instant,
    /// Presentation only: what the pending foreground task does, as its header label.
    working: &'static str,
    /// The environment a pending Quickstart, New localnet or Start is bringing up.
    starting: Option<String>,
    workspace_path: WorkspacePath,
    localnet_startup_timeout: Duration,
    workspace: Option<DeveloperWorkspace>,
    names: Vec<String>,
    new_name: String,
    localnet_dialog: Option<LocalnetDialog>,
    /// The open Go to list.
    jump: Option<jump::Jump>,
    /// Where this window's preferences are kept; headless desktops keep none.
    preferences_path: Option<PathBuf>,
    /// The preferences last read or saved.
    preferences: preferences::Preferences,
    profiles: UiResult<Vec<String>>,
    private_dialog: bool,
    private_alias: String,
    private_network: String,
    attaching: Option<String>,
    attachment_poll_pending: bool,
    attachment_progress: Option<ManagedDataspaceStatus>,
    selected: Option<Selection>,
    peer: usize,
    view: View,
    error: Option<String>,
    notice: Option<String>,
    reset_intent: bool,
    last_poll: Instant,
    brand: Option<brand::Brand>,
    /// Structured blocks from the observed validator's canonical stream, newest first.
    blocks_feed: VecDeque<ledger::BlockRow>,
    latest_height: Option<u64>,
    /// Every validator's newest block, compared on Home; cleared with the network.
    block_tips: home::BlockTips,
    /// Accounts and holdings from the observed validator; cleared with the network.
    ledger: Option<accounts::LedgerSnapshot>,
    ledger_error: Option<String>,
    /// A committed block or submission made the ledger snapshot outdated.
    ledger_stale: bool,
    last_ledger_refresh: Instant,
    accounts_filter: String,
    quick: accounts::QuickActions,
    activity_kind: ledger::ActivityKind,
    activity_filter: String,
    /// `None` reads the supervisor log.
    logs_source: Option<usize>,
    endpoint_peer: usize,
    /// Last explicit status read for a specific validator in this generation.
    connection: Option<(usize, UiResult<u64>)>,
    /// The block drilled into from the Blocks view.
    block_view: Option<block_view::BlockView>,
    inspector: inspect::Inspector,
    query: StateQueryKind,
    page: Option<StatePage>,
    filter: String,
    activity: VecDeque<ActivityLine>,
    /// Incremented whenever the stream target changes, including a stop on the same peer.
    stream_request: u64,
    opening_streams: bool,
    blocks: Option<(
        ManagedBlockStream,
        BroadcastStream<mochi_core::BlockStreamEvent>,
    )>,
    events: Option<(
        ManagedEventStream,
        BroadcastStream<mochi_core::EventStreamEvent>,
    )>,
    logs: String,
    logs_view: logs::LogsView,
    /// The collection the State view last read; `None` reads when the view opens.
    state_read: Option<StateQueryKind>,
    /// Contract inputs found in the open project; `None` until the search returns.
    project_contracts: Option<Vec<PathBuf>>,
    project_pending: bool,
    drafts: String,
    action: usize,
    asset: String,
    quantity: String,
    destination: String,
    /// Shared by the quick actions and the JSON composer. Quotes only apply to their input revision.
    draft_revision: u64,
    /// Only the form that requested a review can offer to submit it.
    review_origin: View,
    preview: Option<TransactionPreview>,
    /// The reviewed transaction's single submission and how it settled.
    submission: Option<develop::Submission>,
    /// Presentation only: scroll the review card into view on its next frame.
    reveal_review: bool,
    contract_path: String,
    contract_alias: String,
    package: String,
    contract: String,
    locked: bool,
    journal_path: String,
    /// Deployments whose quoted fees fit `auto_approve_cap` in one fee asset skip review.
    auto_approve: bool,
    auto_approve_cap: String,
    /// Resumable deployment journals in the selected network; `None` reads them again.
    saved_deployments: Option<UiResult<Vec<SavedDeployment>>>,
    review: Option<Review>,
    receipt: Option<String>,
    publication: PublicationForm,
    publication_output: Option<PublicationOutput>,
    /// Chart arrivals and celebration petals.
    motion: viz::Motion,
    /// The Contracts view's call and view form.
    call: develop::CallForm,
    /// Contract verification and the instruction catalog; independent of any network.
    proofs: proofs::ProofsView,
}

impl Desktop {
    fn new(
        creation: &eframe::CreationContext<'_>,
        path: PathBuf,
        localnet_startup_timeout: Duration,
    ) -> Self {
        theme::install(&creation.egui_ctx);
        theme::install_fonts(&creation.egui_ctx);
        let mut app = Self::model(path);
        app.localnet_startup_timeout = localnet_startup_timeout;
        app.sender.bind_window(&creation.egui_ctx);
        app.brand = brand::Brand::load(&creation.egui_ctx);
        // Without an application-state directory the window still opens, with the defaults.
        app.preferences_path = mochi_core::developer::desktop_preferences_path().ok();
        if let Some(path) = &app.preferences_path {
            app.preferences = preferences::Preferences::load(path);
            app.preferences.apply(&creation.egui_ctx);
        }
        app.open();
        app
    }

    fn model(path: PathBuf) -> Self {
        let (sender, receiver) = mpsc::channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        let error = runtime
            .as_ref()
            .err()
            .map(|e| format!("Cannot start desktop task runtime: {e}"));
        Self {
            runtime: runtime.ok(),
            sender: UiSender::new(sender, Waker::noop().clone()),
            receiver,
            observation: None,
            epoch: 0,
            busy: false,
            foreground: false,
            busy_since: Instant::now(),
            working: "Working",
            starting: None,
            workspace_path: WorkspacePath::new(path),
            localnet_startup_timeout: DEFAULT_LOCALNET_STARTUP_TIMEOUT,
            workspace: None,
            names: Vec::new(),
            new_name: "local".into(),
            localnet_dialog: None,
            jump: None,
            preferences_path: None,
            preferences: preferences::Preferences::default(),
            profiles: Ok(Vec::new()),
            private_dialog: false,
            private_alias: "myapp".into(),
            private_network: String::new(),
            attaching: None,
            attachment_poll_pending: false,
            attachment_progress: None,
            selected: None,
            peer: 0,
            view: View::Home,
            error,
            notice: None,
            reset_intent: false,
            last_poll: Instant::now(),
            brand: None,
            blocks_feed: VecDeque::new(),
            latest_height: None,
            block_tips: home::BlockTips::default(),
            ledger: None,
            ledger_error: None,
            ledger_stale: false,
            last_ledger_refresh: Instant::now(),
            accounts_filter: String::new(),
            quick: accounts::QuickActions::default(),
            activity_kind: ledger::ActivityKind::All,
            activity_filter: String::new(),
            logs_source: None,
            endpoint_peer: 0,
            connection: None,
            block_view: None,
            inspector: inspect::Inspector::default(),
            query: StateQueryKind::Accounts,
            page: None,
            filter: String::new(),
            activity: VecDeque::new(),
            stream_request: 0,
            opening_streams: false,
            blocks: None,
            events: None,
            logs: String::new(),
            logs_view: logs::LogsView::default(),
            state_read: None,
            project_contracts: None,
            project_pending: false,
            drafts: "[]".into(),
            action: 0,
            asset: String::new(),
            quantity: "1".into(),
            destination: String::new(),
            draft_revision: 0,
            review_origin: View::Accounts,
            preview: None,
            submission: None,
            reveal_review: false,
            contract_path: String::new(),
            contract_alias: String::new(),
            package: String::new(),
            contract: String::new(),
            locked: false,
            journal_path: String::new(),
            auto_approve: false,
            auto_approve_cap: "100".into(),
            saved_deployments: None,
            review: None,
            receipt: None,
            publication: PublicationForm::default(),
            publication_output: None,
            motion: viz::Motion::default(),
            call: develop::CallForm::default(),
            proofs: proofs::ProofsView::default(),
        }
    }

    /// Run a task the developer asked for; `working` names it in the header until it settles.
    fn spawn(&mut self, working: &'static str, work: impl FnOnce() -> Message + Send + 'static) {
        self.error = None;
        self.notice = None;
        self.spawn_task(work);
        self.foreground = true;
        self.working = working;
    }

    fn spawn_task(&mut self, work: impl FnOnce() -> Message + Send + 'static) {
        self.cancel_observation();
        self.busy = true;
        self.foreground = false;
        self.starting = None;
        self.busy_since = Instant::now();
        self.sender.spawn(self.epoch, work);
    }

    fn spawn_observation(
        &mut self,
        kind: ObservationKind,
        work: impl FnOnce() -> Message + Send + 'static,
    ) {
        if self
            .observation
            .as_ref()
            .is_some_and(|(pending, _)| *pending == kind)
        {
            return;
        }
        self.cancel_observation();
        let (sender, receiver) = mpsc::channel();
        self.observation = Some((kind, receiver));
        UiSender::new(sender, self.sender.waker.clone()).spawn(self.epoch, work);
    }

    fn cancel_observation(&mut self) {
        if let Some((ObservationKind::Ledger, _)) = self.observation.take() {
            // A superseded balance read may have consumed the dirty flag. Refresh it again.
            self.ledger_stale = true;
        }
    }

    fn next_update(&mut self) -> Option<(u64, Message)> {
        if let Ok(update) = self.receiver.try_recv() {
            return Some(update);
        }
        match self.observation.as_ref()?.1.try_recv() {
            Ok(update) => {
                self.observation = None;
                Some(update)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.cancel_observation();
                None
            }
        }
    }

    fn clear_network(&mut self) {
        self.cancel_observation();
        self.selected = None;
        self.peer = 0;
        self.disconnect_streams();
        self.page = None;
        self.state_read = None;
        self.logs.clear();
        self.logs_view.read = None;
        self.logs_view.pending = false;
        self.logs_view.error = None;
        self.project_pending = false;
        self.activity.clear();
        self.blocks_feed.clear();
        self.motion.clear_blocks();
        self.block_view = None;
        self.inspector = inspect::Inspector::default();
        self.call = develop::CallForm::default();
        self.saved_deployments = None;
        self.latest_height = None;
        self.block_tips = home::BlockTips::default();
        self.ledger = None;
        self.ledger_error = None;
        self.ledger_stale = false;
        // Generated test keys live only as long as the environment they were made for.
        self.quick = accounts::QuickActions::default();
        self.accounts_filter.clear();
        self.drafts = "[]".into();
        self.asset.clear();
        self.destination.clear();
        self.quantity = "1".into();
        self.contract_alias.clear();
        self.journal_path.clear();
        self.auto_approve = false;
        self.logs_source = None;
        self.endpoint_peer = 0;
        self.connection = None;
        self.submission = None;
        self.invalidate_review();
        self.receipt = None;
        self.publication_output = None;
        self.publication.operation_id.clear();
        self.notice = None;
        self.reset_intent = false;
    }

    // Observations can withdraw a stale network, but completed evidence belongs to its
    // original operation and survives until an explicit selection or replacement action.
    fn retain_completed_evidence(&mut self, observe: impl FnOnce(&mut Self)) {
        let receipt = self.receipt.take();
        let notice = self.notice.take();
        let publication_output = self.publication_output.take();
        let operation_id = std::mem::take(&mut self.publication.operation_id);
        observe(self);
        self.receipt = receipt;
        self.notice = notice;
        self.publication_output = publication_output;
        self.publication.operation_id = operation_id;
    }

    fn withdraw_observed_network(&mut self) {
        self.retain_completed_evidence(Self::clear_network);
    }

    fn install_observed_workspace(&mut self, opened: Opened) {
        self.retain_completed_evidence(|desktop| desktop.install_opened(opened));
    }

    fn open(&mut self) {
        self.open_with(open_workspace);
    }

    fn open_with(
        &mut self,
        opener: impl FnOnce(PathBuf, Duration) -> UiResult<Opened> + Send + 'static,
    ) {
        self.workspace_path.open_error = None;
        let path = self.workspace_path.native.clone();
        let timeout = self.localnet_startup_timeout;
        self.spawn("Opening", move || Message::Opened(opener(path, timeout)));
    }

    /// Commit the change only after opening succeeds. A failed attempt leaves the old
    /// generation, its streams and any in-memory account keys available.
    fn replace_workspace(&mut self, opened: Opened) {
        self.epoch = self.epoch.wrapping_add(1);
        self.clear_network();
        self.workspace_path = WorkspacePath::new(opened.workspace.project_path().to_owned());
        self.new_name = "local".into();
        self.localnet_dialog = None;
        self.profiles = Ok(Vec::new());
        self.private_dialog = false;
        self.attaching = None;
        self.attachment_progress = None;
        self.attachment_poll_pending = false;
        self.contract_path.clear();
        self.package.clear();
        self.contract.clear();
        self.project_contracts = None;
        self.install_opened(opened);
    }

    fn select(&mut self, name: String) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        self.epoch = self.epoch.wrapping_add(1);
        self.clear_network();
        self.spawn("Switching", move || {
            Message::Selected(
                workspace
                    .select(&name)
                    .map_err(|e| e.to_string())
                    .and_then(|expected| load_context_selection(&workspace, &expected)),
            )
        });
    }

    fn lifecycle(&mut self, start: bool) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        let captured = self
            .selected
            .as_ref()
            .map(|selected| selected.network.clone());
        let name = self.new_name.trim().to_owned();
        let starting = captured.as_ref().map_or_else(
            || name.clone(),
            |network| network.prepared().context.name.clone(),
        );
        self.spawn(if start { "Starting" } else { "Stopping" }, move || {
            if start {
                if let Some(network) = captured {
                    complete_localnet_start(
                        || {
                            workspace
                                .start(&network)
                                .map(|status| (status.phase, status.failure))
                                .map_err(|e| e.to_string())
                        },
                        || load_network_selection(&workspace, network.clone()),
                        || {
                            workspace
                                .contexts()
                                .map(|contexts| {
                                    contexts.into_iter().map(|context| context.name).collect()
                                })
                                .map_err(|e| e.to_string())
                        },
                    )
                } else {
                    complete_localnet_creation(&workspace, &name)
                }
            } else {
                Message::Selected(
                    captured
                        .ok_or_else(|| "Select an environment before stopping it.".to_owned())
                        .and_then(|network| {
                            workspace.stop(&network).map_err(|e| e.to_string())?;
                            load_network_selection(&workspace, network)
                        }),
                )
            }
        });
        self.starting = start.then_some(starting);
    }

    fn start_localnet(&mut self, name: String) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        let starting = name.clone();
        self.spawn("Starting", move || {
            complete_localnet_creation(&workspace, &name)
        });
        self.starting = Some(starting);
    }

    fn attach(&mut self) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        let alias = self.private_alias.trim().to_owned();
        let network = self.private_network.clone();
        if alias.is_empty()
            || !self
                .profiles
                .as_ref()
                .is_ok_and(|profiles| profiles.contains(&network))
        {
            return;
        }
        let captured = self
            .selected
            .as_ref()
            .map(|selected| selected.network.clone());
        self.epoch = self.epoch.wrapping_add(1);
        self.private_dialog = false;
        self.attaching = Some(alias.clone());
        self.attachment_poll_pending = false;
        self.attachment_progress = None;
        self.last_poll = Instant::now();
        // A failed attachment must not discard completed work or adopt a mutable name.
        self.retain_completed_evidence(|desktop| {
            desktop.clear_network();
            desktop.spawn("Attaching", move || {
                let outcome = workspace
                    .start_dataspace(&alias, &network, &alias)
                    .map_err(|e| e.to_string());
                let refreshed =
                    inspect_workspace_with_selection(workspace, |workspace| match &outcome {
                        Ok(status) => {
                            load_context_selection(workspace, &status.local.context).map(Some)
                        }
                        Err(_) => captured
                            .map(|network| load_network_selection(workspace, network))
                            .transpose(),
                    });
                Message::Attached {
                    result: outcome.map(|status| attachment_notice(&status.attachment)),
                    refreshed,
                }
            });
        });
    }

    fn observe_attachment(&mut self) {
        let (Some(workspace), Some(name)) = (self.workspace.clone(), self.attaching.clone()) else {
            return;
        };
        self.attachment_poll_pending = true;
        self.last_poll = Instant::now();
        self.sender.spawn(self.epoch, move || {
            let result = workspace.dataspace_status(&name).map_err(|e| e.to_string());
            Message::AttachmentObserved { name, result }
        });
    }

    fn install_opened(&mut self, opened: Opened) {
        self.workspace = Some(opened.workspace);
        self.names = opened.names;
        self.profiles = opened.profiles;
        if let Ok(profiles) = &self.profiles
            && !profiles.contains(&self.private_network)
        {
            self.private_network = profiles.first().cloned().unwrap_or_default();
        }
        match opened.selected {
            Ok(Some(selected)) => self.install_selection(selected),
            Ok(None) => self.clear_network(),
            Err(error) => {
                self.clear_network();
                self.error = Some(error);
            }
        }
    }

    fn refresh_selection(&mut self) {
        let (Some(workspace), Some(selected)) = (self.workspace.clone(), self.selected.as_ref())
        else {
            return;
        };
        let network = selected.network.clone();
        self.last_poll = Instant::now();
        // A background failure withdraws live context without erasing completed deployment evidence.
        self.spawn_observation(ObservationKind::Selection, move || {
            Message::SelectionObserved(load_network_selection(&workspace, network))
        });
    }

    fn install_selection(&mut self, selection: Selection) {
        let changed = self
            .selected
            .as_ref()
            .is_none_or(|old| old.network.prepared() != selection.network.prepared());
        if changed {
            self.clear_network();
        }
        let name = selection.network.prepared().context.name.clone();
        self.new_name = name.clone();
        if !self.names.contains(&name) {
            self.names.push(name);
            self.names.sort();
        }
        if selection.phase == ManagedPhase::Ready && !self.ready() {
            self.ledger_stale = true;
        }
        if selection.phase != ManagedPhase::Ready {
            self.connection = None;
            self.state_read = None;
            self.call.reviewing = false;
            self.auto_approve = false;
            self.invalidate_review();
        }
        self.selected = Some(selection);
        self.last_poll = Instant::now();
        self.connect_streams();
    }

    fn disconnect_streams(&mut self) {
        self.stream_request = self.stream_request.wrapping_add(1);
        self.opening_streams = false;
        self.blocks = None;
        self.events = None;
    }

    fn connect_streams(&mut self) {
        let Some(selected) = self.selected.as_ref() else {
            return;
        };
        if selected.phase != ManagedPhase::Ready {
            self.disconnect_streams();
            return;
        }
        if self.opening_streams || (self.blocks.is_some() && self.events.is_some()) {
            return;
        }
        let Some(runtime) = &self.runtime else {
            return;
        };
        let handle = runtime.handle().clone();
        let network = selected.network.clone();
        let peer = self.peer;
        let request = self.stream_request;
        self.opening_streams = true;
        // The SDK checks the original generation on disk and builds the HTTP client here.
        self.sender.spawn(self.epoch, move || {
            let streams = network
                .ledger_reader(peer)
                .map(|reader| {
                    let label = format!("validator {}", peer + 1);
                    (
                        ManagedBlockStream::spawn(&handle, label.clone(), reader.clone()),
                        ManagedEventStream::spawn(&handle, label, reader),
                    )
                })
                .map_err(|e| e.to_string());
            Message::StreamsOpened { request, streams }
        });
    }

    fn poll(&mut self) {
        if self.proofs.poll() {
            self.motion.celebrate();
        }
        for received in 1..=UPDATES_PER_FRAME {
            let Some((epoch, message)) = self.next_update() else {
                break;
            };
            if received == UPDATES_PER_FRAME {
                self.sender.waker.wake_by_ref();
            }
            if epoch != self.epoch {
                continue;
            }
            match message {
                Message::Review {
                    summary,
                    evidence,
                    decision,
                } => {
                    self.review = Some(Review {
                        summary,
                        evidence,
                        decision,
                    });
                    continue;
                }
                Message::Progress(progress) => {
                    push_activity(&mut self.activity, progress);
                    continue;
                }
                Message::AttachmentObserved { name, result } => {
                    if self.attaching.as_deref() == Some(&name) {
                        self.attachment_poll_pending = false;
                        if let Ok(Some(status)) = result {
                            self.attachment_progress = Some(status);
                        }
                    }
                    continue;
                }
                Message::StreamsOpened { request, streams } => {
                    if self.opening_streams && self.stream_request == request {
                        self.opening_streams = false;
                        match streams {
                            Ok((blocks, events)) => {
                                let block_rx = blocks.subscribe().into();
                                let event_rx = events.subscribe().into();
                                self.blocks = Some((blocks, block_rx));
                                self.events = Some((events, event_rx));
                            }
                            Err(error) => self.error = Some(error),
                        }
                    }
                    continue;
                }
                Message::BlockTips { prepared, tips } => {
                    self.record_block_tips(&prepared, tips);
                    continue;
                }
                Message::LogTail {
                    prepared,
                    source,
                    result,
                } => {
                    self.record_log_tail(&prepared, source, result);
                    continue;
                }
                Message::ProjectContracts { root, found } => {
                    self.record_project_contracts(&root, found);
                    continue;
                }
                _ => {
                    self.busy = false;
                    self.foreground = false;
                    self.starting = None;
                }
            }
            match message {
                Message::Opened(result) => match result {
                    Ok(opened) => self.replace_workspace(opened),
                    Err(error) if self.workspace.is_some() => {
                        self.workspace_path.open_error = Some(error);
                    }
                    Err(error) => self.error = Some(error),
                },
                Message::Selected(result) => match result {
                    Ok(selected) => self.install_selection(selected),
                    Err(error) => {
                        self.clear_network();
                        self.error = Some(error);
                    }
                },
                Message::SelectionObserved(result) => {
                    let result = result.and_then(|selection| {
                        validate_retained_selection(
                            self.selected
                                .as_ref()
                                .map(|current| current.network.prepared()),
                            selection.network.prepared(),
                        )?;
                        Ok(selection)
                    });
                    match result {
                        Ok(selected) => self.install_selection(selected),
                        Err(error) => {
                            self.withdraw_observed_network();
                            self.error = Some(error);
                        }
                    }
                }
                Message::LocalnetStarted { result, names } => {
                    match names {
                        Ok(names) => self.names = names,
                        Err(error) => self.error = Some(error),
                    }
                    match result {
                        Ok(selected) => {
                            self.install_selection(selected);
                            self.motion.celebrate();
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Message::Reset(result) => match result {
                    Ok(names) => {
                        self.clear_network();
                        self.names = names;
                        self.notice = Some(
                            "Local data reset. Any remote attachment history remains retained."
                                .into(),
                        );
                    }
                    Err(error) => self.error = Some(error),
                },
                Message::Ledger(result) => match result {
                    Ok(snapshot) => {
                        self.ledger = Some(snapshot);
                        self.ledger_error = None;
                    }
                    Err(error) => self.ledger_error = Some(error),
                },
                Message::State(result) => match result {
                    Ok(page) => self.page = Some(page),
                    Err(error) => self.error = Some(error),
                },
                Message::Connection { peer, result } => {
                    if self.ready() {
                        self.connection = Some((peer, result));
                    }
                }
                Message::Logs(result) => match result {
                    Ok(logs) => self.logs = logs,
                    Err(error) => self.error = Some(error),
                },
                Message::Block { height, result } => {
                    // A read for a block the developer has since left is dropped.
                    if let Some(view) = self
                        .block_view
                        .as_mut()
                        .filter(|view| view.height == height)
                    {
                        let _profile = self.selected.as_ref().map(|selected| {
                            iroha_data_model::account::address::ChainDiscriminantGuard::enter(
                                selected.network.address_discriminant(),
                            )
                        });
                        view.receive(result);
                    }
                }
                Message::ContractLoaded(result) => self.call.loaded(result),
                Message::CallInspected(result) => self.call.inspected(result),
                Message::ContractResult(invocation) => {
                    // A self-grant can apply before a later stage fails.
                    self.ledger_stale |= invocation.mutated;
                    self.call.record(*invocation);
                }
                Message::SavedDeployments(result) => self.saved_deployments = Some(result),
                Message::Previewed { revision, .. } if revision != self.draft_revision => continue,
                Message::Previewed { result, drafts, .. } => match result {
                    Ok(preview) => {
                        if let Some(drafts) = drafts {
                            self.drafts = drafts;
                        }
                        self.preview = Some(preview);
                        self.submission = None;
                        self.reveal_review = true;
                    }
                    Err(error) => self.error = Some(error),
                },
                Message::Submitted {
                    revision,
                    hash,
                    result,
                } => {
                    if self
                        .submission
                        .as_ref()
                        .is_none_or(|submission| submission.hash != hash)
                    {
                        continue;
                    }
                    let unchanged = revision == self.draft_revision;
                    // Rejected transactions still pay their fees, so balances change either way.
                    self.ledger_stale = true;
                    if let Ok(SubmissionOutcome::Applied { block_height }) = &result {
                        self.notice = Some(format!("Applied in block {block_height}."));
                        // Offer the new token without replacing a newer edit.
                        if unchanged
                            && let Some(definition) = self
                                .preview
                                .as_ref()
                                .filter(|preview| preview.hash() == hash)
                                .and_then(develop::created_token)
                        {
                            self.quick.definition = definition;
                            self.quick.kind = accounts::QuickKind::Mint;
                        }
                    }
                    if let Some(submission) = &mut self.submission {
                        submission.outcome = Some(result);
                        self.reveal_review = unchanged;
                    }
                }
                Message::Deployed {
                    prefill,
                    result,
                    refreshed,
                } => {
                    self.review = None;
                    // Deploying and resuming both change which journals are resumable.
                    self.saved_deployments = None;
                    match refreshed {
                        Ok(opened) => self.install_observed_workspace(opened),
                        Err(_) if result.is_ok() => {
                            self.withdraw_observed_network();
                            self.notice = Some(
                                "Deployment applied. Workspace observation is unavailable; reopen the workspace to refresh it.".into(),
                            );
                        }
                        Err(error) => {
                            self.withdraw_observed_network();
                            self.error = Some(error);
                        }
                    }
                    match result {
                        Ok(receipt) => {
                            if let Some(prefill) = prefill {
                                self.call.deployed(prefill);
                            }
                            self.receipt = Some(receipt);
                            self.motion.celebrate();
                        }
                        Err(error) => self.error = Some(error),
                    }
                }
                Message::Published { result, refreshed } => {
                    match refreshed {
                        Ok(opened) => self.install_observed_workspace(opened),
                        Err(error) => {
                            self.withdraw_observed_network();
                            self.error = Some(format!("Workspace refresh failed: {error}."))
                        }
                    }
                    match result {
                        Ok(output) => self.publication_output = Some(output),
                        Err(error) => self.error = Some(error),
                    }
                }
                Message::Attached { result, refreshed } => {
                    self.attaching = None;
                    self.attachment_poll_pending = false;
                    self.attachment_progress = None;
                    if result.is_ok() {
                        // Completed attachment replaces the previous operation's presentation,
                        // even if the new workspace observation is unavailable.
                        self.clear_network();
                    }
                    match refreshed {
                        Ok(opened) if result.is_ok() => self.install_opened(opened),
                        Ok(opened) => self.install_observed_workspace(opened),
                        Err(error) => {
                            self.withdraw_observed_network();
                            self.error = Some(error);
                        }
                    }
                    match result {
                        Ok(message) => self.notice = Some(message),
                        Err(error) => self.error = Some(error),
                    }
                }
                Message::Review { .. }
                | Message::Progress(_)
                | Message::AttachmentObserved { .. }
                | Message::BlockTips { .. }
                | Message::LogTail { .. }
                | Message::ProjectContracts { .. }
                | Message::StreamsOpened { .. } => {}
            }
        }
        if let Some((_, receiver)) = self.blocks.as_mut() {
            let (feed, latest, stale) = (
                &mut self.blocks_feed,
                &mut self.latest_height,
                &mut self.ledger_stale,
            );
            drain_stream(
                receiver,
                &self.sender.waker,
                &mut self.activity,
                block_activity,
                |event, line| {
                    if let mochi_core::BlockStreamEvent::Block {
                        summary,
                        block,
                        raw_len,
                    } = event
                        && let Some(height) =
                            ledger::record_block(feed, summary, Some(block.clone()), *raw_len)
                    {
                        line.block = Some(height);
                        *latest = Some(latest.map_or(height, |current| current.max(height)));
                        *stale = true;
                    }
                },
            );
        }
        if let Some((_, receiver)) = self.events.as_mut() {
            drain_stream(
                receiver,
                &self.sender.waker,
                &mut self.activity,
                event_activity,
                |event, line| self.inspector.record(event, &mut line.transactions),
            );
        }
        if self.attaching.is_some()
            && !self.attachment_poll_pending
            && self.last_poll.elapsed() >= ATTACHMENT_INTERVAL
        {
            self.observe_attachment();
        } else if !self.busy
            && self.observation.is_none()
            && self.selected.is_some()
            && self.last_poll.elapsed() >= STATUS_INTERVAL
        {
            self.refresh_selection();
        }
        // An opened block that the feed no longer holds is read from the observed validator.
        if !self.busy
            && self.ready()
            && self
                .block_view
                .as_ref()
                .is_some_and(block_view::BlockView::wants_body)
        {
            self.fetch_open_block();
        }
        // Commits mark balances stale. Idle chains only need an initial read or a failed read retried.
        if self.wants_ledger()
            && self.observation.is_none()
            && !self.busy
            && self.ready()
            && self.last_ledger_refresh.elapsed() >= self.ledger_interval()
        {
            self.refresh_ledger();
        }
        self.poll_block_tips();
        self.poll_logs();
    }

    fn wants_ledger(&self) -> bool {
        matches!(self.view, View::Home | View::Accounts | View::Composer)
            && (self.ledger_stale || self.ledger.is_none() || self.ledger_error.is_some())
    }

    fn ledger_interval(&self) -> Duration {
        // A failed read on an idle network needs a retry even if no new block arrives.
        if self.ledger_error.is_some() && !self.ledger_stale {
            Duration::from_secs(15)
        } else {
            LEDGER_INTERVAL
        }
    }

    fn refresh_ledger(&mut self) {
        let Some(selected) = &self.selected else {
            return;
        };
        if self.busy
            || selected.phase != ManagedPhase::Ready
            || matches!(self.observation, Some((ObservationKind::Ledger, _)))
        {
            return;
        }
        let Some(handle) = self.runtime.as_ref().map(|r| r.handle().clone()) else {
            return;
        };
        let network = selected.network.clone();
        let peer = self.peer;
        self.ledger_stale = false;
        self.last_ledger_refresh = Instant::now();
        // Background observation: keep the foreground notice, such as a just-applied hash.
        self.spawn_observation(ObservationKind::Ledger, move || {
            Message::Ledger(fetch_ledger(&handle, &network, peer))
        });
    }

    /// Stream from another validator. Observations bound to the previous one are dropped.
    fn observe_peer(&mut self, index: usize) {
        if self.busy || index == self.peer {
            return;
        }
        self.cancel_observation();
        self.peer = index;
        self.activity.retain(|line| !line.streamed);
        self.invalidate_review();
        self.disconnect_streams();
        self.page = None;
        self.state_read = None;
        self.blocks_feed.clear();
        self.motion.clear_blocks();
        self.block_view = None;
        self.inspector = inspect::Inspector::default();
        self.latest_height = None;
        self.ledger = None;
        self.ledger_error = None;
        self.connect_streams();
    }

    /// Accept a contract dropped anywhere on the window as deployment input.
    fn reset_contract_options(&mut self) {
        self.contract_alias.clear();
        self.package.clear();
        self.contract.clear();
        self.auto_approve = false;
    }

    fn stage_contract(&mut self, path: &str) {
        if self.contract_path != path {
            self.reset_contract_options();
            path.clone_into(&mut self.contract_path);
        }
        self.view = View::Contracts;
    }

    fn accept_dropped_files(&mut self, context: &egui::Context) {
        let dropped = context.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect::<Vec<_>>()
        });
        let Some(path) = dropped.into_iter().next() else {
            return;
        };
        // A dropped source always opens one choice of local proof or deployment review.
        if is_proof_report(&path) {
            self.view = View::Proofs;
            self.submit_proof(&path);
            return;
        }
        if !develop::is_contract_input(&path) {
            self.error = Some(format!(
                "Mochi deploys .ko sources, .to bytecode, Musubi.toml manifests and package directories; {} is none of these.",
                path.display()
            ));
            return;
        }
        // A lossy rendering could name a different file, so only exact Unicode paths are taken.
        let Some(text) = path.to_str() else {
            self.error = Some(
                "The dropped path is not valid Unicode; type it into Contract path instead.".into(),
            );
            return;
        };
        self.stage_contract(text);
        let name = path.file_name().map_or_else(
            || text.to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let action = if is_kotodama_source(&path) {
            "Prove or prepare deployment"
        } else {
            "Prepare deployment"
        };
        widgets::notify(context, format!("{name} · {action}"));
    }

    fn resolve_proof_path(&self, path: &std::path::Path) -> PathBuf {
        match &self.workspace {
            Some(workspace) => workspace.resolve_path(path),
            None => self.workspace_path.native.join(path),
        }
    }

    /// Open a proof report, or prove a Kotodama source away from the window's thread.
    fn submit_proof(&mut self, path: &std::path::Path) {
        let path = self.resolve_proof_path(path);
        self.proofs.submit(
            &path,
            || Ok(Arc::new(NativeRunner) as Arc<dyn ProofRunner>),
            &self.sender.waker,
        );
    }

    fn proofs(&mut self, ui: &mut egui::Ui) {
        if let Some(path) = self.proofs.show(ui, self.brand.as_ref()) {
            self.submit_proof(&path);
        }
        if let Some(path) = self.proofs.take_source() {
            if let Some(input) = path.to_str() {
                self.stage_contract(input);
            } else {
                self.error = Some("The source path cannot be shown as Unicode.".into());
            }
        }
    }

    /// Read one page of the chosen collection. `asked` reads are the developer's own; the read
    /// that fills a just-opened view runs quietly.
    fn fetch_state(&mut self, next: bool, asked: bool) {
        let Some(selected) = &self.selected else {
            return;
        };
        let network = selected.network.clone();
        let peer = self.peer;
        let kind = self.query;
        let cursor = if next {
            self.page.as_ref().and_then(|p| p.cursor.clone())
        } else {
            None
        };
        let Some(handle) = self.runtime.as_ref().map(|r| r.handle().clone()) else {
            return;
        };
        self.state_read = Some(kind);
        let read = move || {
            Message::State((|| {
                let client = network.observer(peer).map_err(|e| e.to_string())?;
                let reader = network.ledger_reader(peer).map_err(|e| e.to_string())?;
                let result = handle
                    .block_on(run_state_query(
                        client,
                        &reader,
                        &network.signer(),
                        network.address_discriminant(),
                        kind,
                        cursor,
                        std::num::NonZeroU64::new(50),
                    ))
                    .map_err(|e| e.to_string());
                network.validate().map_err(|e| e.to_string())?;
                result
            })())
        };
        if asked {
            self.spawn("Reading state", read);
        } else {
            self.spawn_task(read);
        }
    }

    fn deploy(&mut self, resume: bool) {
        // Recovery always requests a new decision on the retained plan.
        let auto_cap = if self.auto_approve && !resume {
            match self.auto_approve_cap.trim().parse::<Quantity>() {
                Ok(cap) if !cap.is_zero() => self.ready().then_some(cap),
                _ => {
                    self.error = Some("Automatic approval needs a positive fee cap.".into());
                    return;
                }
            }
        } else {
            None
        };
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        let mut captured = self
            .selected
            .as_ref()
            .map(|selected| selected.network.clone());
        let path = workspace.resolve_path(std::path::Path::new(if resume {
            &self.journal_path
        } else {
            &self.contract_path
        }));
        let alias = if self.contract_alias.trim().is_empty() {
            None
        } else {
            Some(self.contract_alias.trim().to_owned())
        };
        let package = optional_selector(&self.package);
        let contract = optional_selector(&self.contract);
        let locked = self.locked;
        let sender = self.sender.clone();
        let epoch = self.epoch;
        self.receipt = None;
        self.spawn("Deploying", move || {
            let result = (|| {
                let mut review = |preflight: &mochi_core::developer::DeploymentPreflight| {
                    if let Some(cap) = &auto_cap
                        && let Some(fees) =
                            fee_totals(preflight).and_then(|totals| within_cap(&totals, cap))
                    {
                        // The developer opted in; Activity keeps what was approved and why.
                        let _ = sender.send((
                            epoch,
                            Message::Progress(format!(
                                "Approved {} automatically: fees {fees}, within the {cap} cap",
                                preflight.contract_alias
                            )),
                        ));
                        return Ok(());
                    }
                    let summary = deployment_summary(preflight);
                    let evidence = norito::json::to_string_pretty(&preflight.to_json()?)?;
                    let (decision, answer) = mpsc::channel();
                    sender
                        .send((
                            epoch,
                            Message::Review {
                                summary,
                                evidence,
                                decision,
                            },
                        ))
                        .map_err(|_| std::io::Error::other("desktop closed before review"))?;
                    if !answer.recv().unwrap_or(false) {
                        return Err(
                            std::io::Error::other("deployment cancelled before dispatch").into(),
                        );
                    }
                    Ok(())
                };
                let mut progress = |event: mochi_core::developer::DeploymentProgress| {
                    let _ = sender.send((epoch, Message::Progress(event.to_string())));
                };
                let completed = if resume {
                    workspace.resume(&path, captured.as_ref(), &mut review, &mut progress)
                } else {
                    let input = ContractInput::from_path(&path, package, contract, locked)
                        .map_err(|e| e.to_string())?;
                    let alias = alias
                        .map(|value| value.parse())
                        .transpose()
                        .map_err(|e| format!("Invalid contract alias: {e}"))?;
                    workspace.deploy(&input, captured.as_ref(), alias, &mut review, &mut progress)
                }
                .map_err(|e| e.to_string())?;
                captured = Some(completed.network);
                let run = completed.outcome.map_err(|e| e.to_string())?;
                let mut result = run.execution_summary();
                if let Some(lifecycle) = &run.lifecycle {
                    result.push('\n');
                    result.push_str(&lifecycle.summary());
                }
                if let Some(parent) = run.parent_summary() {
                    result.push('\n');
                    result.push_str(&parent);
                }
                result.push('\n');
                result.push_str(
                    &norito::json::to_string_pretty(&run.to_json().map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?,
                );
                let prefill = CallPrefill {
                    alias: run.receipt.contract_alias.to_string(),
                    deployment_hash: run.receipt.commit.hash.clone(),
                    entrypoint: run
                        .lifecycle
                        .as_ref()
                        .map(|guidance| guidance.hook.name.clone()),
                    arguments: run.lifecycle.as_ref().map(|guidance| {
                        develop::argument_template(guidance.hook.params.iter().map(|parameter| {
                            (parameter.name.as_str(), parameter.type_name.as_str())
                        }))
                    }),
                };
                Ok((result, prefill))
            })();
            let (result, prefill) = match result {
                Ok((receipt, prefill)) => (Ok(receipt), Some(prefill)),
                Err(error) => (Err(error), None),
            };
            let refreshed = inspect_workspace_selection(workspace, captured);
            Message::Deployed {
                prefill,
                result,
                refreshed,
            }
        });
    }

    fn publish_package(&mut self, action: PublicationAction) {
        if self.busy {
            return;
        }
        let action = match self.publication.action(action) {
            Ok(action) => action,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        let mut captured = self
            .selected
            .as_ref()
            .map(|selected| selected.network.clone());
        let manifest = PathBuf::from(if self.publication.manifest.is_empty() {
            "."
        } else {
            &self.publication.manifest
        });
        self.publication_output = None;
        self.notice = None;
        self.spawn("Publishing", move || {
            let result = (|| {
                let completed = workspace
                    .publish_package(&manifest, captured.as_ref(), action)
                    .map_err(|error| error.to_string())?;
                captured = Some(completed.network);
                PublicationOutput::from_outcome(
                    completed.outcome.map_err(|error| error.to_string())?,
                )
            })();
            Message::Published {
                result,
                refreshed: inspect_workspace_selection(workspace, captured),
            }
        });
    }

    fn ready(&self) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|s| s.phase == ManagedPhase::Ready)
    }

    fn review_dialog(&mut self, context: &egui::Context) {
        let Some(review) = &self.review else {
            return;
        };
        let palette = theme::palette(context);
        let mut decision = None;
        let viewport = context.content_rect();
        let width = (viewport.width() - 48.0).clamp(160.0, 760.0);
        let evidence_height = (viewport.height() - 220.0).clamp(40.0, 400.0);
        // Only the explicit buttons decide; clicking outside the dialog withholds approval.
        egui::Modal::new(egui::Id::unique("deployment-review")).show(context, |ui| {
            ui.set_width(width);
            widgets::card_title(ui, icon::CONTRACTS, "Review deployment");
            if review.summary.is_empty() {
                ui.label(
                    egui::RichText::new("Review the exact deployment and quoted fees")
                        .strong()
                        .color(palette.text),
                );
            }
            for (index, line) in review.summary.iter().enumerate() {
                let text = egui::RichText::new(line).color(palette.text);
                ui.add(
                    egui::Label::new(if index == 0 {
                        text.strong().size(15.0)
                    } else {
                        text
                    })
                    .wrap(),
                );
            }
            ui.add_space(4.0);
            // The exact signed plan stays one click away; the summary above is what most
            // reviews need. Without a summary the plan is the review, so it starts open.
            egui::CollapsingHeader::new("Exact signed plan and quotes")
                .id_salt("deployment-review-evidence")
                .default_open(review.summary.is_empty())
                .show(ui, |ui| {
                    egui::Frame::new()
                        .fill(palette.inset)
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(evidence_height)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&review.evidence).monospace(),
                                        )
                                        .wrap(),
                                    );
                                });
                        });
                });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(widgets::primary_button(palette, "Deploy with these fees"))
                    .clicked()
                {
                    decision = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    decision = Some(false);
                }
            });
        });
        if let Some(accepted) = decision
            && let Some(review) = self.review.take()
        {
            let _ = review.decision.send(accepted);
        }
    }

    fn private_dataspace_dialog(&mut self, context: &egui::Context) {
        if !self.private_dialog {
            return;
        }
        let palette = theme::palette(context);
        let modal = egui::Modal::new(egui::Id::unique("private-dataspace")).show(context, |ui| {
            ui.set_width(460.0);
            widgets::card_title(ui, icon::PRIVATE, "Private data space");
            ui.add_space(4.0);
            widgets::hint(
                ui,
                "Run four private validators here and connect them to your selected network.",
            );
            widgets::hint(
                ui,
                "Contract data stays on this computer. The parent receives certified commitments.",
            );
            ui.add_space(6.0);
            let submitted = dialog_field(ui, "Name", &mut self.private_alias);
            ui.label(widgets::eyebrow(palette, "Parent network"));
            let available = match &self.profiles {
                Ok(profiles) if !profiles.is_empty() => {
                    egui::ComboBox::from_id_salt("private-network")
                        .selected_text(&self.private_network)
                        .show_ui(ui, |ui| {
                            for name in profiles {
                                ui.selectable_value(&mut self.private_network, name.clone(), name);
                            }
                        });
                    true
                }
                Ok(_) => {
                    widgets::banner(
                        ui,
                        widgets::Tone::Info,
                        "This installation has no network profiles. Install a bundle that includes your network.",
                        false,
                    );
                    false
                }
                Err(error) => {
                    widgets::banner(
                        ui,
                        widgets::Tone::Warning,
                        &format!(
                            "Installed network profiles are unavailable. Localnets remain available.\n{}",
                            bounded_text(error)
                        ),
                        false,
                    );
                    false
                }
            };
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    self.private_dialog = false;
                }
                let allowed = available
                    && !self.busy
                    && self.workspace.is_some()
                    && !self.private_alias.trim().is_empty();
                if ui
                    .add_enabled(
                        allowed,
                        widgets::primary_button(palette, "Start private data space"),
                    )
                    .clicked()
                    || (submitted && allowed)
                {
                    self.attach();
                }
            });
        });
        if modal.should_close() {
            self.private_dialog = false;
        }
    }

    fn reset_dialog(&mut self, context: &egui::Context) {
        if !self.reset_intent {
            return;
        }
        let palette = theme::palette(context);
        let modal = egui::Modal::new(egui::Id::unique("reset-environment")).show(context, |ui| {
            ui.set_width(440.0);
            widgets::card_title(ui, icon::RESET, "Reset local environment?");
            ui.add_space(4.0);
            widgets::banner(
                ui,
                widgets::Tone::Warning,
                "This removes the stopped environment's local keys and ledger. Its old ledger cannot be restored. Remote attachment history remains retained.",
                false,
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    self.reset_intent = false;
                }
                if ui
                    .add_enabled(
                        !self.busy,
                        widgets::tonal_button("Reset local data", palette.on_sakura, palette.aka),
                    )
                    .clicked()
                {
                    self.reset_intent = false;
                    if let (Some(workspace), Some(selected)) =
                        (self.workspace.clone(), &self.selected)
                    {
                        let network = selected.network.clone();
                        self.spawn("Resetting", move || {
                            Message::Reset(
                                workspace
                                    .reset(&network)
                                    .map_err(|e| e.to_string())
                                    .and_then(|_| {
                                        workspace
                                            .contexts()
                                            .map(|contexts| {
                                                contexts.into_iter().map(|c| c.name).collect()
                                            })
                                            .map_err(|e| e.to_string())
                                    }),
                            )
                        });
                    }
                }
            });
        });
        if modal.should_close() {
            self.reset_intent = false;
        }
    }
}

impl Desktop {
    fn show(&mut self, ui: &mut egui::Ui) {
        let context = ui.ctx().clone();
        let palette = theme::palette(&context);
        self.accept_dropped_files(&context);
        self.shortcuts(&context);
        egui::Panel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(palette.panel)
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| self.header(ui));
        egui::Panel::top("status")
            .frame(
                egui::Frame::new()
                    .fill(palette.panel)
                    .inner_margin(egui::Margin::symmetric(20, 8)),
            )
            .show(ui, |ui| self.status_strip(ui));
        egui::Panel::left("navigation")
            .resizable(false)
            .exact_size(200.0)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel)
                    .inner_margin(egui::Margin::symmetric(10, 8)),
            )
            .show(ui, |ui| self.navigation(ui));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.background)
                    .inner_margin(egui::Margin::symmetric(24, 16)),
            )
            .show(ui, |ui| {
                self.banners(ui);
                egui::ScrollArea::vertical()
                    .id_salt(self.view.label())
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        match self.view {
                            View::Home => self.home(ui),
                            View::Accounts => self.accounts(ui),
                            View::Blocks => self.blocks(ui),
                            View::Activity => self.activity(ui),
                            View::State => self.state(ui),
                            View::Composer => self.composer(ui),
                            View::Transactions => self.transactions(ui),
                            View::Contracts => self.contracts(ui),
                            View::Proofs => self.proofs(ui),
                            View::Packages => self.packages(ui),
                            View::Endpoints => self.endpoints(ui),
                            View::Logs => self.logs(ui),
                        }
                        ui.add_space(24.0);
                    });
                if context.input(|input| !input.raw.hovered_files.is_empty()) {
                    let rect = ui.max_rect();
                    let painter = context.layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::unique("mochi-drop-overlay"),
                    ));
                    painter.rect_filled(
                        rect,
                        egui::CornerRadius::same(16),
                        palette.background.gamma_multiply(0.85),
                    );
                    painter.rect_stroke(
                        rect.shrink(10.0),
                        egui::CornerRadius::same(16),
                        egui::Stroke::new(2.0, palette.sakura),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        if self.view == View::Proofs {
                            format!("{}  {}", icon::DROP, proofs::DROP_HINT)
                        } else {
                            format!(
                                "{}  Drop a contract to review it or a proof report to read it",
                                icon::DROP
                            )
                        },
                        egui::FontId::proportional(22.0),
                        palette.sakura,
                    );
                }
            });
        self.inspector_window(&context);
        self.reset_dialog(&context);
        if let Some(dialog) = &mut self.localnet_dialog
            && let Some(action) = dialog.show(&context, &self.names, self.busy)
        {
            self.localnet_dialog = None;
            if let LocalnetDialogAction::Start(name) = action {
                self.start_localnet(name);
            }
        }
        self.private_dataspace_dialog(&context);
        self.review_dialog(&context);
        self.jump_window(&context);
        self.keep_preferences(&context);
        viz::paint_shower(&context, &mut self.motion);
        widgets::show_toasts(&context);
        // Worker completions and streams wake the window themselves. Only live observations
        // with an actual deadline need a timer; animations schedule their own frames.
        if self.attaching.is_some() && !self.attachment_poll_pending {
            context.request_repaint_after(
                ATTACHMENT_INTERVAL.saturating_sub(self.last_poll.elapsed()),
            );
        }
        if !self.busy
            && self.ready()
            && self.runtime.is_some()
            && self
                .block_view
                .as_ref()
                .is_some_and(block_view::BlockView::wants_body)
        {
            context.request_repaint();
        }
        if !self.busy && self.observation.is_none() && self.selected.is_some() {
            context.request_repaint_after(STATUS_INTERVAL.saturating_sub(self.last_poll.elapsed()));
            if self.ready() && self.runtime.is_some() && self.wants_ledger() {
                context.request_repaint_after(
                    self.ledger_interval()
                        .saturating_sub(self.last_ledger_refresh.elapsed()),
                );
            }
        }
        if self.ready()
            && self.runtime.is_some()
            && self.view == View::Home
            && !self.block_tips.pending
        {
            let delay = self.block_tips.started.map_or(Duration::ZERO, |started| {
                home::BLOCK_TIP_INTERVAL.saturating_sub(started.elapsed())
            });
            context.request_repaint_after(delay);
        }
        if let Some(delay) = self.logs_due() {
            context.request_repaint_after(delay);
        }
    }

    /// Save appearance choices when any control or zoom shortcut changed them.
    fn keep_preferences(&mut self, context: &egui::Context) {
        let current = preferences::Preferences::of(context);
        if current == self.preferences {
            return;
        }
        self.preferences = current;
        if let Some(path) = &self.preferences_path
            && let Err(error) = current.save(path)
        {
            widgets::notify(context, format!("Preferences were not saved: {error}"));
        }
    }
}

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        self.show(ui);
    }
}

fn optional_selector(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn complete_localnet_creation(workspace: &DeveloperWorkspace, name: &str) -> Message {
    let started = workspace.create_localnet(name).map_err(|e| e.to_string());
    let expected = started
        .as_ref()
        .map(|status| status.context.clone())
        .map_err(Clone::clone);
    complete_localnet_start(
        || started.map(|status| (status.phase, status.failure)),
        || load_context_selection(workspace, &expected?),
        || {
            workspace
                .contexts()
                .map(|contexts| contexts.into_iter().map(|context| context.name).collect())
                .map_err(|e| e.to_string())
        },
    )
}

// Both startup controls retain the menu on ordinary failure. Only a Ready return followed
// by a fresh Ready observation can replace the desktop selection; the shared store owns it.
fn complete_localnet_start(
    start: impl FnOnce() -> UiResult<(ManagedPhase, Option<String>)>,
    observe: impl FnOnce() -> UiResult<Selection>,
    names: impl FnOnce() -> UiResult<Vec<String>>,
) -> Message {
    let result = start().and_then(|(phase, failure)| {
        require_ready_localnet(phase, failure.as_deref())?;
        let selection = observe()?;
        require_ready_localnet(selection.phase, selection.failure.as_deref())?;
        Ok(selection)
    });
    let names = names();
    Message::LocalnetStarted { result, names }
}

/// What a deployment review approves: the contract, its address and the most it can cost.
fn deployment_summary(preflight: &mochi_core::developer::DeploymentPreflight) -> Vec<String> {
    let mut lines = vec![match &preflight.previous_contract_address {
        Some(previous) => format!("Upgrade {} (replaces {previous})", preflight.contract_alias),
        None => format!("Deploy {} as a new contract", preflight.contract_alias),
    }];
    lines.push(format!("Address {}", preflight.contract_address));
    let count = preflight.fee_quotes.len();
    let fees = match fee_totals(preflight) {
        Some(totals) if totals.is_empty() => "no fees".to_owned(),
        Some(totals) => totals
            .iter()
            .map(|(asset, total)| format!("up to {total} {asset}"))
            .collect::<Vec<_>>()
            .join(" + "),
        None => "too large to total".to_owned(),
    };
    lines.push(format!(
        "{count} signed transaction{} · fees {fees}",
        if count == 1 { "" } else { "s" }
    ));
    lines
}

/// Quoted maximum fees per fee asset, in quote order; `None` if a total overflows.
fn fee_totals(
    preflight: &mochi_core::developer::DeploymentPreflight,
) -> Option<Vec<(String, Quantity)>> {
    let mut totals: Vec<(String, Quantity)> = Vec::new();
    for component in preflight
        .fee_quotes
        .iter()
        .flat_map(|quote| &quote.components)
    {
        let asset = component.asset_definition_id.to_string();
        match totals.iter_mut().find(|(known, _)| *known == asset) {
            Some((_, total)) => *total = total.checked_add(&component.max_amount).ok()?,
            None => totals.push((asset, component.max_amount.clone())),
        }
    }
    Some(totals)
}

/// The fees an automatic-approval cap admits: one fee asset, totalling at most `cap`.
fn within_cap(totals: &[(String, Quantity)], cap: &Quantity) -> Option<String> {
    match totals {
        [] => Some("none".to_owned()),
        [(asset, total)] if total <= cap => Some(format!("up to {total} {asset}")),
        _ => None,
    }
}

fn require_ready_localnet(phase: ManagedPhase, failure: Option<&str>) -> UiResult<()> {
    if phase == ManagedPhase::Ready {
        return Ok(());
    }
    let mut message = format!(
        "Localnet startup ended in {phase:?}. Its prepared generation is retained; choose its name from the environment menu to inspect or resume it."
    );
    if let Some(failure) = failure {
        message.push(' ');
        message.push_str(&bounded_text(failure));
    }
    Err(message)
}

fn attachment_phase(status: &ManagedAttachmentStatus) -> &'static str {
    if status.stage == ManagedAttachmentPhase::Attached && status.parent_confirmed.is_none() {
        "awaiting verified receipt"
    } else {
        status.stage.as_str()
    }
}

// The action banner persists while the parent card polls for newer receipts.
fn attachment_notice(status: &ManagedAttachmentStatus) -> String {
    if status.stage == ManagedAttachmentPhase::Attached && status.parent_confirmed.is_some() {
        format!("Parent {} confirmed attachment.", status.network)
    } else {
        format!("Parent {} · {}", status.network, attachment_phase(status))
    }
}

fn attachment_summary(status: &ManagedAttachmentStatus) -> String {
    let mut summary = format!("Parent {} · {}", status.network, attachment_phase(status));
    if let Some(confirmed) = &status.parent_confirmed {
        summary.push_str(&format!(
            " · last confirmed child block #{} in parent block #{}",
            confirmed.child.height, confirmed.parent_height
        ));
    }
    summary
}

fn attachment_details(ui: &mut egui::Ui, status: &ManagedAttachmentStatus) {
    let palette = theme::palette(ui.ctx());
    ui.label(egui::RichText::new(attachment_summary(status)).color(palette.text));
    if let Some(cursor) = &status.local_successor {
        ui.label(
            egui::RichText::new(format!("Last observed private block #{}", cursor.height))
                .color(palette.muted),
        );
    }
    if let Some(wallet) = &status.wallet_status {
        ui.label(egui::RichText::new(format!("Parent operation: {wallet}")).color(palette.muted));
    }
    if let Some(failure) = &status.failure {
        ui.colored_label(palette.aka, failure.to_string());
    }
}

/// Accounts and holdings of the exact captured generation, read through one validator.
fn fetch_ledger(
    handle: &tokio::runtime::Handle,
    network: &ManagedNetwork,
    peer: usize,
) -> UiResult<accounts::LedgerSnapshot> {
    let reader = network.ledger_reader(peer).map_err(|e| e.to_string())?;
    let (accounts, holdings, definitions) = handle
        .block_on(mochi_core::state::ledger_pages(&reader))
        .map_err(|e| e.to_string())?;
    network.validate().map_err(|e| e.to_string())?;
    Ok(accounts::LedgerSnapshot::new(
        accounts,
        holdings,
        &definitions,
    ))
}

#[derive(Debug, Default)]
struct ActivityLine {
    text: String,
    /// When this window received it.
    at_ms: u64,
    streamed: bool,
    /// Navigation targets only come from typed events, never arbitrary status text.
    block: Option<u64>,
    transactions: Vec<String>,
    lowercase: std::cell::OnceCell<String>,
}

impl ActivityLine {
    fn matches(&self, lowercase_filter: &str) -> bool {
        lowercase_filter.is_empty()
            || self
                .lowercase
                .get_or_init(|| self.text.to_lowercase())
                .contains(lowercase_filter)
            || self
                .transactions
                .iter()
                .any(|hash| hash.to_ascii_lowercase().contains(lowercase_filter))
    }
}

fn push_activity(activity: &mut VecDeque<ActivityLine>, value: String) {
    let text = if value.len() <= 4096 {
        value
    } else {
        bounded_text(&value)
    };
    activity.push_back(ActivityLine {
        text,
        at_ms: ledger::now_ms(),
        ..ActivityLine::default()
    });
    while activity.len() > 256 {
        activity.pop_front();
    }
}

fn bounded_text(value: &str) -> String {
    value.chars().take(4096).collect()
}

fn block_activity(event: &mochi_core::BlockStreamEvent) -> String {
    use mochi_core::BlockStreamEvent;
    match event {
        BlockStreamEvent::Block {
            summary, raw_len, ..
        } => format!(
            "Block #{} · {} transactions · {} rejected · {} bytes · {}",
            summary.height,
            summary.transaction_count,
            summary.rejected_transaction_count,
            raw_len,
            bounded_text(&summary.hash_hex)
        ),
        BlockStreamEvent::Text { text } => bounded_text(text),
        BlockStreamEvent::DecodeError { error } => {
            format!("Block {:?}: {}", error.stage, bounded_text(&error.message))
        }
        BlockStreamEvent::Lagged { skipped } => format!("Block stream skipped {skipped} messages"),
        BlockStreamEvent::Closed => "Block stream closed".into(),
    }
}

fn event_activity(event: &mochi_core::EventStreamEvent) -> String {
    use mochi_core::EventStreamEvent;
    match event {
        EventStreamEvent::Event {
            summary, raw_len, ..
        } => format!(
            "{} · {} · {} bytes · {}",
            summary.category.label(),
            bounded_text(&summary.label),
            raw_len,
            bounded_text(summary.detail.as_deref().unwrap_or_default())
        ),
        EventStreamEvent::Text { text } => bounded_text(text),
        EventStreamEvent::DecodeError { error } => {
            format!("Event {:?}: {}", error.stage, bounded_text(&error.message))
        }
        EventStreamEvent::Lagged { skipped } => format!("Event stream skipped {skipped} messages"),
        EventStreamEvent::Closed => "Event stream closed".into(),
    }
}

fn drain_stream<T: Clone + Send + 'static>(
    receiver: &mut BroadcastStream<T>,
    waker: &Waker,
    activity: &mut VecDeque<ActivityLine>,
    summarize: impl Fn(&T) -> String,
    mut record: impl FnMut(&T, &mut ActivityLine),
) {
    let mut cx = Context::from_waker(waker);
    for _ in 0..UPDATES_PER_FRAME {
        match Pin::new(&mut *receiver).poll_next(&mut cx) {
            Poll::Ready(Some(Ok(event))) => {
                push_activity(activity, summarize(&event));
                if let Some(line) = activity.back_mut() {
                    line.streamed = true;
                    record(&event, line);
                }
            }
            Poll::Ready(Some(Err(BroadcastStreamRecvError::Lagged(count)))) => push_activity(
                activity,
                format!(
                    "Stream display skipped {count} messages; inspect canonical block history for complete data."
                ),
            ),
            Poll::Pending | Poll::Ready(None) => return,
        }
    }
    // We reached the per-frame limit before registering interest in the next arrival.
    waker.wake_by_ref();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish_observation(desktop: &mut Desktop) {
        let (_, receiver) = desktop.observation.take().unwrap();
        let message = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        desktop.sender.send(message).unwrap();
        desktop.poll();
    }

    /// Run a frame for shape and interaction assertions without a texture renderer.
    pub(super) fn run_headless_frame(
        context: &egui::Context,
        input: egui::RawInput,
        draw: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let mut output = context.run_ui(input, draw);
        // These tests inspect shapes and input effects; no renderer owns their textures.
        output.textures_delta.clear();
        output
    }

    pub(super) fn render_frame(
        context: &egui::Context,
        events: Vec<egui::Event>,
        draw: &mut impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        render_sized_frame(context, egui::vec2(1280.0, 900.0), events, draw)
    }

    fn render_sized_frame(
        context: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        draw: &mut impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        run_headless_frame(
            context,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |context| draw(context),
        )
    }

    pub(super) fn text_position(output: &egui::FullOutput, expected: &str) -> Option<egui::Pos2> {
        fn find(shape: &egui::Shape, expected: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == expected => {
                    // In horizontal_wrapped, egui lays out a link from the start
                    // of the entire row. Only its glyphs are clickable.
                    let row = text.galley.rows.first()?;
                    Some(text.pos + row.rect_without_leading_space().center().to_vec2())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, expected)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|shape| find(&shape.shape, expected))
    }

    pub(super) fn click_label(
        context: &egui::Context,
        label: &str,
        mut draw: impl FnMut(&mut egui::Ui),
    ) {
        // A window needs its measured previous frame before testing pointer hit regions.
        let _ = render_frame(context, Vec::new(), &mut draw);
        let output = render_frame(context, Vec::new(), &mut draw);
        let pos = text_position(&output, label).expect("requested control is rendered");
        for pressed in [true, false] {
            let _ = render_frame(
                context,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                &mut draw,
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn initial_workspace_keeps_native_path_when_its_display_names_another_path() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt as _};

        let temporary = tempfile::tempdir().unwrap();
        let original = temporary
            .path()
            .join(OsString::from_vec(b"project-\xff".to_vec()));
        let displayed = PathBuf::from(original.to_string_lossy().as_ref());
        // Unix paths retain arbitrary bytes, but macOS filesystems reject this filename.
        // Linux additionally exercises two real directories with distinct native identities.
        #[cfg(target_os = "linux")]
        {
            std::fs::create_dir(&original).unwrap();
            std::fs::create_dir(&displayed).unwrap();
            assert_ne!(
                original.canonicalize().unwrap(),
                displayed.canonicalize().unwrap()
            );
        }

        let mut desktop = Desktop::model(original.clone());
        assert_eq!(desktop.workspace_path.native, original);
        let context = egui::Context::default();
        let _ = render_frame(&context, Vec::new(), &mut |context| {
            egui::CentralPanel::default().show(context, |ui| {
                desktop.workspace_path.show(ui);
            });
        });
        assert_eq!(desktop.workspace_path.text, displayed.to_string_lossy());
        assert_eq!(desktop.workspace_path.native, original);
        #[cfg(target_os = "linux")]
        assert_eq!(
            desktop.workspace_path.native.canonicalize().unwrap(),
            original.canonicalize().unwrap()
        );
        assert_ne!(desktop.workspace_path.native, displayed);
    }

    #[test]
    fn workspace_open_requests_preserve_default_and_explicit_localnet_timeout() {
        for selected_timeout in [Duration::from_secs(30), Duration::from_secs(180)] {
            let mut desktop = Desktop::model(PathBuf::from("first"));
            assert_eq!(desktop.localnet_startup_timeout, Duration::from_secs(30));
            desktop.localnet_startup_timeout = selected_timeout;
            for path in [PathBuf::from("first"), PathBuf::from("reopened workspace")] {
                desktop.workspace_path = WorkspacePath::new(path.clone());
                // Exercise the real open dispatcher without discovering an installed runtime
                // or creating managed state. Even a failed open must preserve the launch option.
                desktop.open_with(move |actual_path, actual_timeout| {
                    assert_eq!(actual_path, path);
                    assert_eq!(actual_timeout, selected_timeout);
                    Err("deliberate workspace-open failure".into())
                });
                let completion = desktop
                    .receiver
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                desktop.sender.send(completion).unwrap();
                desktop.poll();
                assert!(!desktop.busy);
                assert_eq!(desktop.localnet_startup_timeout, selected_timeout);
                assert_eq!(
                    desktop.error.as_deref(),
                    Some("deliberate workspace-open failure")
                );
            }
        }
    }

    #[test]
    fn workspace_editor_selects_the_explicitly_pasted_path() {
        let mut path = WorkspacePath::new(PathBuf::new());
        let context = egui::Context::default();
        let mut editor = None;
        let _ = render_frame(&context, Vec::new(), &mut |context| {
            egui::CentralPanel::default().show(context, |ui| {
                editor = Some(path.show(ui).id);
            });
        });
        assert_eq!(path.native, PathBuf::new());
        context.memory_mut(|memory| memory.request_focus(editor.unwrap()));
        let selected = "a workspace/with spaces";
        let _ = render_frame(
            &context,
            vec![egui::Event::Paste(selected.into())],
            &mut |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    path.show(ui);
                });
            },
        );
        assert_eq!(path.text, selected);
        assert_eq!(path.native, PathBuf::from(selected));
    }

    #[test]
    fn new_localnet_dialog_emits_only_the_explicit_available_name() {
        let names = vec!["local".into(), "local-2".into(), "private".into()];
        let mut dialog = LocalnetDialog::new(&names);
        assert_eq!(dialog.name, "local-3");
        dialog.name = "  contracts  ".into();
        let context = egui::Context::default();
        let mut requested = None;
        click_label(&context, "Create localnet", |context| {
            if let Some(action) = dialog.show(context.ctx(), &names, false) {
                requested = Some(action);
            }
        });
        assert!(
            matches!(requested, Some(LocalnetDialogAction::Start(name)) if name == "contracts")
        );
        assert_eq!(names, ["local", "local-2", "private"]);
    }

    #[test]
    fn new_localnet_dialog_refuses_retained_names_empty_names_and_busy_work() {
        let names = vec!["local".into(), "private".into()];
        for (name, busy) in [(" private ", false), ("  ", false), ("new", true)] {
            let context = egui::Context::default();
            let mut dialog = LocalnetDialog { name: name.into() };
            let mut requested = None;
            click_label(&context, "Create localnet", |context| {
                if let Some(action) = dialog.show(context.ctx(), &names, busy) {
                    requested = Some(action);
                }
            });
            assert!(requested.is_none());
        }
        let context = egui::Context::default();
        let mut dialog = LocalnetDialog::new(&names);
        let mut requested = None;
        click_label(&context, "Cancel", |context| {
            if let Some(action) = dialog.show(context.ctx(), &names, false) {
                requested = Some(action);
            }
        });
        assert!(matches!(requested, Some(LocalnetDialogAction::Cancel)));
    }

    #[test]
    fn failed_new_localnet_keeps_current_observations_and_exposes_retained_name() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop.new_name = "original".into();
        desktop.names = vec!["original".into()];
        desktop.logs = "original validator logs".into();
        desktop.receipt = Some("original deployment receipt".into());
        desktop
            .sender
            .send((
                0,
                Message::LocalnetStarted {
                    result: Err("startup timed out; prepared generation retained".into()),
                    names: Ok(vec!["contracts".into(), "original".into()]),
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(!desktop.busy);
        assert_eq!(desktop.new_name, "original");
        assert_eq!(desktop.names, ["contracts", "original"]);
        assert_eq!(desktop.logs, "original validator logs");
        assert_eq!(
            desktop.receipt.as_deref(),
            Some("original deployment receipt")
        );
        assert!(
            desktop
                .error
                .as_deref()
                .unwrap()
                .contains("generation retained")
        );
    }

    #[test]
    fn primary_start_timeout_exposes_retained_name_without_selecting_it() {
        let calls = std::cell::RefCell::new(Vec::new());
        // Exercise the production completion owner at the existing UI string-error boundary.
        // The managed store can retain a generation before returning this original timeout.
        let timeout = "localnet startup did not complete within 30s";
        let completion = complete_localnet_start(
            || {
                calls.borrow_mut().push("start");
                Err(timeout.into())
            },
            || panic!("a failed start cannot select its observation"),
            || {
                calls.borrow_mut().push("names");
                Ok(vec!["contracts".into()])
            },
        );
        assert_eq!(*calls.borrow(), ["start", "names"]);
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop.new_name = "contracts".into();
        desktop.sender.send((desktop.epoch, completion)).unwrap();
        desktop.poll();
        assert!(!desktop.busy);
        assert_eq!(desktop.names, ["contracts"]);
        assert_eq!(desktop.new_name, "contracts");
        assert!(desktop.selected.is_none());
        assert_eq!(desktop.error.as_deref(), Some(timeout));
    }

    #[test]
    fn primary_start_failed_status_keeps_retained_menu_and_prior_observations() {
        let calls = std::cell::RefCell::new(Vec::new());
        let completion = complete_localnet_start(
            || {
                calls.borrow_mut().push("start");
                Ok((ManagedPhase::Failed, Some("exact readiness failure".into())))
            },
            || panic!("Ok(Failed) is not permission to install a selection"),
            || {
                calls.borrow_mut().push("names");
                Ok(vec!["contracts".into(), "original".into()])
            },
        );
        assert_eq!(*calls.borrow(), ["start", "names"]);
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop.new_name = "original".into();
        desktop.names = vec!["original".into()];
        desktop.logs = "original validator logs".into();
        desktop.receipt = Some("original deployment receipt".into());
        desktop.sender.send((desktop.epoch, completion)).unwrap();
        desktop.poll();
        assert!(!desktop.busy);
        assert_eq!(desktop.names, ["contracts", "original"]);
        assert_eq!(desktop.new_name, "original");
        assert!(desktop.selected.is_none());
        assert_eq!(desktop.logs, "original validator logs");
        assert_eq!(
            desktop.receipt.as_deref(),
            Some("original deployment receipt")
        );
        let error = desktop.error.as_deref().unwrap();
        assert!(error.contains("startup ended in Failed"));
        assert!(error.contains("prepared generation is retained"));
        assert!(error.contains("exact readiness failure"));
    }

    #[test]
    fn primary_start_keeps_original_error_when_retained_name_refresh_also_fails() {
        for started in [
            Err("original timeout".into()),
            Ok((ManagedPhase::Ready, None)),
        ] {
            let calls = std::cell::RefCell::new(Vec::new());
            let expected = if started.is_err() {
                "original timeout"
            } else {
                "original observation failure"
            };
            let completion = complete_localnet_start(
                || {
                    calls.borrow_mut().push("start");
                    started
                },
                || {
                    calls.borrow_mut().push("observe");
                    Err("original observation failure".into())
                },
                || {
                    calls.borrow_mut().push("names");
                    Err("retained name refresh failure".into())
                },
            );
            assert_eq!(
                *calls.borrow(),
                if expected == "original timeout" {
                    vec!["start", "names"]
                } else {
                    vec!["start", "observe", "names"]
                }
            );
            let mut desktop = Desktop::model(PathBuf::from("unused"));
            desktop.busy = true;
            desktop.names = vec!["original".into()];
            desktop.logs = "original validator logs".into();
            desktop.receipt = Some("original deployment receipt".into());
            desktop.sender.send((desktop.epoch, completion)).unwrap();
            desktop.poll();
            assert!(!desktop.busy);
            assert_eq!(desktop.names, ["original"]);
            assert!(desktop.selected.is_none());
            assert_eq!(desktop.logs, "original validator logs");
            assert_eq!(
                desktop.receipt.as_deref(),
                Some("original deployment receipt")
            );
            assert_eq!(desktop.error.as_deref(), Some(expected));
        }
    }

    #[test]
    fn new_localnet_selection_requires_ready_even_when_start_returned_a_status() {
        assert!(require_ready_localnet(ManagedPhase::Ready, None).is_ok());
        for phase in [
            ManagedPhase::Stopped,
            ManagedPhase::Starting,
            ManagedPhase::Failed,
        ] {
            let error = require_ready_localnet(phase, Some("exact readiness failure")).unwrap_err();
            assert!(error.contains(&format!("{phase:?}")));
            assert!(error.contains("prepared generation is retained"));
            assert!(error.contains("exact readiness failure"));
        }
    }

    #[test]
    fn automatic_observation_keeps_the_foreground_failure_until_another_action() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.error = Some("new localnet failed; prepared generation retained".into());
        desktop.notice = Some("Original foreground observation".into());
        desktop.last_poll = Instant::now() - Duration::from_secs(6);
        // Exercise the exact task owner used by refresh_selection, without creating a
        // managed context or invoking native filesystem/process services from a UI test.
        desktop.spawn_observation(ObservationKind::Selection, || {
            Message::Logs(Ok("original context observation".into()))
        });
        assert!(!desktop.busy);
        assert_eq!(
            desktop.error.as_deref(),
            Some("new localnet failed; prepared generation retained")
        );
        finish_observation(&mut desktop);
        assert!(!desktop.busy);
        assert_eq!(desktop.logs, "original context observation");
        assert_eq!(
            desktop.notice.as_deref(),
            Some("Original foreground observation")
        );
        assert_eq!(
            desktop.error.as_deref(),
            Some("new localnet failed; prepared generation retained")
        );
        desktop.spawn("Working", || Message::Logs(Ok("explicit action".into())));
        assert!(desktop.error.is_none());
        assert!(desktop.notice.is_none());
        let completion = desktop
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        desktop.sender.send(completion).unwrap();
        desktop.poll();
        assert_eq!(desktop.logs, "explicit action");
    }

    #[test]
    fn deployment_review_is_visible_and_waits_for_explicit_approval_in_every_view() {
        for view in View::ALL {
            let mut desktop = Desktop::model(PathBuf::from("unused"));
            desktop.busy = true;
            desktop.view = view;
            let (decision, answer) = mpsc::channel();
            desktop
                .sender
                .send((
                    0,
                    Message::Review {
                        summary: Vec::new(),
                        evidence: "exact original signed intent and quoted fees".into(),
                        decision,
                    },
                ))
                .unwrap();
            desktop.poll();
            let context = egui::Context::default();
            let _ = render_frame(&context, Vec::new(), &mut |context| desktop.show(context));
            let output = render_frame(&context, Vec::new(), &mut |context| desktop.show(context));
            assert!(
                text_position(&output, "exact original signed intent and quoted fees").is_some()
            );
            assert!(matches!(answer.try_recv(), Err(mpsc::TryRecvError::Empty)));
            assert!(desktop.busy);
            click_label(&context, "Deploy with these fees", |context| {
                desktop.show(context)
            });
            assert_eq!(answer.try_recv(), Ok(true));
            assert!(desktop.review.is_none());
            assert!(
                desktop.busy,
                "approval does not fabricate deployment completion"
            );
        }
    }

    #[test]
    fn deployment_review_leads_with_its_summary_and_keeps_the_plan_one_click_away() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        let (decision, answer) = mpsc::channel();
        desktop.review = Some(Review {
            summary: vec![
                "Deploy hello.universal as a new contract".into(),
                "1 signed transaction · fees up to 0.003 xor".into(),
            ],
            evidence: "exact signed plan evidence".into(),
            decision,
        });
        let context = egui::Context::default();
        let _ = render_frame(&context, Vec::new(), &mut |context| desktop.show(context));
        let output = render_frame(&context, Vec::new(), &mut |context| desktop.show(context));
        assert!(text_position(&output, "Deploy hello.universal as a new contract").is_some());
        assert!(text_position(&output, "1 signed transaction · fees up to 0.003 xor").is_some());
        assert!(text_position(&output, "exact signed plan evidence").is_none());
        click_label(&context, "Exact signed plan and quotes", |context| {
            desktop.show(context)
        });
        let output = render_frame(&context, Vec::new(), &mut |context| desktop.show(context));
        assert!(text_position(&output, "exact signed plan evidence").is_some());
        assert!(matches!(answer.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn deployment_review_cancel_from_another_view_withholds_approval() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop.view = View::Activity;
        let (decision, answer) = mpsc::channel();
        desktop.review = Some(Review {
            summary: Vec::new(),
            evidence: "exact retained plan".into(),
            decision,
        });
        let context = egui::Context::default();
        click_label(&context, "Cancel", |context| desktop.show(context));
        assert_eq!(answer.try_recv(), Ok(false));
        assert!(desktop.review.is_none());
        assert!(desktop.busy);
    }

    #[test]
    fn deployment_review_keeps_decision_buttons_reachable_in_a_small_viewport() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop.view = View::Home;
        let (decision, answer) = mpsc::channel();
        desktop.review = Some(Review {
            summary: Vec::new(),
            evidence: "a long original signed transaction and exact fee evidence ".repeat(300),
            decision,
        });
        let context = egui::Context::default();
        let size = egui::vec2(360.0, 320.0);
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let _ = render_sized_frame(&context, size, Vec::new(), &mut |context| {
            desktop.show(context)
        });
        let output = render_sized_frame(&context, size, Vec::new(), &mut |context| {
            desktop.show(context)
        });
        for label in ["Deploy with these fees", "Cancel"] {
            let pos = text_position(&output, label).expect("decision button rendered");
            assert!(
                viewport.contains(pos),
                "{label} must remain inside the viewport"
            );
        }
        let pos = text_position(&output, "Cancel").unwrap();
        for pressed in [true, false] {
            let _ = render_sized_frame(
                &context,
                size,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                &mut |context| desktop.show(context),
            );
        }
        assert_eq!(answer.try_recv(), Ok(false));
        assert!(desktop.review.is_none());
    }

    #[test]
    fn deployment_prefills_the_call_card_and_network_withdrawal_discards_it() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop.call.output = Some(Ok("an earlier view".into()));
        desktop
            .sender
            .send((
                0,
                Message::Deployed {
                    prefill: Some(CallPrefill {
                        alias: "counter.universal".into(),
                        deployment_hash: "original".into(),
                        entrypoint: Some("hajimari".into()),
                        arguments: Some(r#"{"start": 0}"#.into()),
                    }),
                    result: Ok("Applied on localnet local".into()),
                    refreshed: Err("observation unavailable".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert_eq!(desktop.call.alias, "counter.universal");
        assert_eq!(desktop.call.entrypoint, "hajimari");
        assert_eq!(desktop.call.arguments, r#"{"start": 0}"#);
        assert!(
            desktop.call.output.is_none(),
            "a new deployment clears old results"
        );
        // The celebration paints over every view without taking input.
        let context = egui::Context::default();
        let _ = render_frame(&context, Vec::new(), &mut |ui| desktop.show(ui));
        desktop.call.alias = "typed.universal".into();
        desktop
            .sender
            .send((
                desktop.epoch,
                Message::Deployed {
                    prefill: None,
                    result: Err("refused before dispatch".into()),
                    refreshed: Err("observation unavailable".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(desktop.call.alias.is_empty());
        assert!(desktop.call.entrypoint.is_empty());
    }

    #[test]
    fn contract_results_show_in_the_call_card_and_calls_mark_balances_stale() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        for (mutated, result, stale) in [
            (false, Ok("{\n  \"cups\": 3\n}".to_owned()), false),
            (true, Err("grant applied, call rejected".to_owned()), true),
            (
                true,
                Ok("counter.universal `bump` applied on local".to_owned()),
                true,
            ),
        ] {
            desktop.ledger_stale = false;
            desktop.busy = true;
            let mut finished = develop::Invocation::default();
            finished.mutated = mutated;
            finished.result = result.clone();
            desktop
                .sender
                .send((desktop.epoch, Message::ContractResult(Box::new(finished))))
                .unwrap();
            desktop.poll();
            assert!(!desktop.busy);
            assert_eq!(desktop.call.output, Some(result));
            assert_eq!(desktop.ledger_stale, stale);
        }
    }

    #[test]
    fn automatic_approval_admits_one_fee_asset_within_its_cap() {
        let quantity = |value: &str| value.parse::<Quantity>().unwrap();
        let cap = quantity("100");
        assert_eq!(within_cap(&[], &cap).as_deref(), Some("none"));
        assert_eq!(
            within_cap(&[("xor#sora".into(), quantity("100"))], &cap).as_deref(),
            Some("up to 100 xor#sora")
        );
        assert_eq!(
            within_cap(&[("xor#sora".into(), quantity("100.001"))], &cap),
            None
        );
        assert_eq!(
            within_cap(
                &[
                    ("xor#sora".into(), quantity("1")),
                    ("val#sora".into(), quantity("1"))
                ],
                &cap
            ),
            None,
            "mixed fee assets always ask first"
        );
    }

    #[test]
    fn automatic_approval_needs_a_positive_cap_before_anything_starts() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.auto_approve = true;
        for cap in ["0", "", "ten"] {
            desktop.error = None;
            desktop.auto_approve_cap = cap.into();
            desktop.deploy(false);
            assert!(!desktop.busy, "{cap:?}");
            assert_eq!(
                desktop.error.as_deref(),
                Some("Automatic approval needs a positive fee cap."),
                "{cap:?}"
            );
        }
    }

    #[test]
    fn saved_deployments_fill_the_resume_picker_until_a_deploy_or_network_change() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        let saved = vec![SavedDeployment {
            alias: "Counter::universal".parse().unwrap(),
            journal: PathBuf::from("state/deployments/local/slot/commit"),
            has_receipt: false,
        }];
        desktop.busy = true;
        desktop
            .sender
            .send((desktop.epoch, Message::SavedDeployments(Ok(saved.clone()))))
            .unwrap();
        desktop.poll();
        assert!(!desktop.busy);
        assert_eq!(desktop.saved_deployments, Some(Ok(saved.clone())));
        // Deploying or resuming changes which journals are resumable, so the picker reloads.
        desktop.busy = true;
        desktop
            .sender
            .send((
                desktop.epoch,
                Message::Deployed {
                    prefill: None,
                    result: Err("deployment cancelled before dispatch".into()),
                    refreshed: Err("generation was replaced".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert_eq!(desktop.saved_deployments, None);
        desktop.saved_deployments = Some(Ok(saved));
        desktop.clear_network();
        assert_eq!(desktop.saved_deployments, None);
    }

    #[test]
    fn completed_deployment_survives_failed_workspace_refresh() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop
            .sender
            .send((
                0,
                Message::Deployed {
                    prefill: None,
                    result: Ok(
                        "Applied on private data space original; exact retained receipt".into(),
                    ),
                    refreshed: Err("generation was replaced".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(!desktop.busy);
        assert!(desktop.error.is_none());
        assert_eq!(
            desktop.receipt.as_deref(),
            Some("Applied on private data space original; exact retained receipt")
        );
        assert!(
            desktop
                .notice
                .as_deref()
                .unwrap()
                .contains("Deployment applied")
        );
        assert!(desktop.selected.is_none());
    }

    #[test]
    fn completed_deployment_survives_automatic_selection_failure_until_explicit_selection() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        let receipt = "Applied on private data space original; exact retained receipt";
        // Drive the real completion and polling owners; this is presentation evidence, not
        // a synthesized native transaction or managed network.
        desktop
            .sender
            .send((
                desktop.epoch,
                Message::Deployed {
                    prefill: None,
                    result: Ok(receipt.into()),
                    refreshed: Err("original workspace observation unavailable".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert_eq!(desktop.receipt.as_deref(), Some(receipt));
        let notice = desktop.notice.clone();
        assert!(notice.as_deref().unwrap().contains("Deployment applied"));
        let epoch = desktop.epoch;
        desktop.logs = "original context log observation".into();
        push_activity(&mut desktop.activity, "original context event".into());

        // Use the same task owner and completion variant as refresh_selection. The context
        // must withdraw on failure while the original completed result remains inspectable.
        desktop.spawn_observation(ObservationKind::Selection, || {
            Message::SelectionObserved(
                Err("automatic observation lost its original context".into()),
            )
        });
        assert!(!desktop.busy);
        finish_observation(&mut desktop);
        assert!(!desktop.busy);
        assert_eq!(desktop.epoch, epoch);
        assert!(desktop.selected.is_none());
        assert!(desktop.blocks.is_none());
        assert!(desktop.events.is_none());
        assert!(desktop.logs.is_empty());
        assert!(desktop.activity.is_empty());
        assert_eq!(desktop.receipt.as_deref(), Some(receipt));
        assert_eq!(desktop.notice, notice);
        assert_eq!(
            desktop.error.as_deref(),
            Some("automatic observation lost its original context")
        );

        desktop
            .sender
            .send((
                epoch.wrapping_add(1),
                Message::SelectionObserved(Err("stale context error".into())),
            ))
            .unwrap();
        desktop.poll();
        assert_eq!(desktop.receipt.as_deref(), Some(receipt));
        assert_eq!(desktop.notice, notice);
        assert_eq!(
            desktop.error.as_deref(),
            Some("automatic observation lost its original context")
        );

        // An explicit selection still follows the original clearing path.
        desktop
            .sender
            .send((
                epoch,
                Message::Selected(Err("explicit selection failed".into())),
            ))
            .unwrap();
        desktop.poll();
        assert!(desktop.receipt.is_none());
        assert!(desktop.notice.is_none());
        assert_eq!(desktop.error.as_deref(), Some("explicit selection failed"));
        assert_eq!(desktop.epoch, epoch);
    }

    #[test]
    fn a_new_foreground_failure_cannot_keep_an_earlier_deployment_success_notice() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop
            .sender
            .send((
                0,
                Message::Deployed {
                    prefill: None,
                    result: Ok("Original Applied deployment receipt".into()),
                    refreshed: Err("original workspace observation unavailable".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(
            desktop
                .notice
                .as_deref()
                .unwrap()
                .contains("Deployment applied")
        );
        // Exercise the real foreground task owner and failed Deployed completion path. No
        // native deployment or authenticated plan is fabricated by this presentation control.
        desktop.spawn("Working", || Message::Deployed {
            prefill: None,
            result: Err("new deployment refused before dispatch".into()),
            refreshed: Err("new workspace observation unavailable".into()),
        });
        assert!(desktop.busy);
        assert!(desktop.notice.is_none());
        let completion = desktop
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        desktop.sender.send(completion).unwrap();
        desktop.poll();
        assert!(!desktop.busy);
        assert_eq!(
            desktop.error.as_deref(),
            Some("new deployment refused before dispatch")
        );
        assert!(desktop.notice.is_none());
    }

    #[test]
    fn parent_status_requires_a_receipt_and_keeps_historical_confirmation_distinct() {
        let mut status = ManagedAttachmentStatus {
            network: "installed".into(),
            stage: ManagedAttachmentPhase::Attached,
            wallet_status: Some("Applied".into()),
            local_successor: None,
            parent_confirmed: None,
            failure: None,
        };
        assert_eq!(
            attachment_summary(&status),
            "Parent installed · awaiting verified receipt"
        );
        assert_eq!(attachment_notice(&status), attachment_summary(&status));
        status.stage = ManagedAttachmentPhase::Unavailable;
        status.parent_confirmed = Some(mochi_core::developer::ManagedConfirmedAnchor {
            parent_height: u64::MAX,
            child: iroha_data_model::private_dataspace::PrivateDataspaceCursor {
                height: 7,
                consensus_hash: [1; 32],
                result: [2; 32],
            },
        });
        let summary = attachment_summary(&status);
        assert!(summary.contains("unavailable"));
        assert!(summary.contains("last confirmed child block #7"));
        assert!(summary.contains(&u64::MAX.to_string()));
        assert_eq!(attachment_notice(&status), "Parent installed · unavailable");
    }

    #[test]
    fn attachment_notice_does_not_freeze_the_latest_receipt() {
        let mut status = ManagedAttachmentStatus {
            network: "fixture".into(),
            stage: ManagedAttachmentPhase::Attached,
            wallet_status: None,
            local_successor: None,
            parent_confirmed: Some(mochi_core::developer::ManagedConfirmedAnchor {
                parent_height: 5,
                child: iroha_data_model::private_dataspace::PrivateDataspaceCursor {
                    height: 1,
                    consensus_hash: [1; 32],
                    result: [2; 32],
                },
            }),
            failure: None,
        };
        let notice = attachment_notice(&status);
        assert_eq!(notice, "Parent fixture confirmed attachment.");
        let receipt = status.parent_confirmed.as_mut().unwrap();
        receipt.parent_height = 6;
        receipt.child.height = 2;
        assert_eq!(notice, attachment_notice(&status));
        assert!(attachment_summary(&status).ends_with("child block #2 in parent block #6"));
    }

    #[test]
    fn attachment_observation_does_not_finish_background_work_or_escape_its_context() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop.attaching = Some("private".into());
        desktop.attachment_poll_pending = true;
        desktop
            .sender
            .send((
                0,
                Message::AttachmentObserved {
                    name: "private".into(),
                    result: Err("generation is still preparing".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(desktop.busy);
        assert!(!desktop.attachment_poll_pending);
        assert!(desktop.error.is_none());
        desktop.attaching = None;
        desktop.attachment_poll_pending = true;
        desktop
            .sender
            .send((
                0,
                Message::AttachmentObserved {
                    name: "private".into(),
                    result: Err("late observation".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(desktop.attachment_poll_pending);
        assert!(desktop.busy);
    }

    #[test]
    fn private_dialog_without_installed_profiles_never_starts_or_invents_a_network() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.private_dialog = true;
        let context = egui::Context::default();
        let output = run_headless_frame(&context, egui::RawInput::default(), |context| {
            desktop.private_dataspace_dialog(context.ctx())
        });
        assert!(!output.shapes.is_empty());
        assert!(!desktop.busy);
        assert!(desktop.attaching.is_none());
        assert!(desktop.private_network.is_empty());
    }

    #[test]
    fn stream_summaries_bound_untrusted_text_and_show_lifecycle() {
        assert_eq!(
            block_activity(&mochi_core::BlockStreamEvent::Closed),
            "Block stream closed"
        );
        assert_eq!(
            event_activity(&mochi_core::EventStreamEvent::Closed),
            "Event stream closed"
        );
        let event = mochi_core::BlockStreamEvent::Text {
            text: "界".repeat(5000),
        };
        assert_eq!(block_activity(&event).chars().count(), 4096);
        assert!(event_activity(&mochi_core::EventStreamEvent::Lagged { skipped: 5 }).contains('5'));
    }

    #[test]
    fn optional_package_selectors_preserve_simple_source_default() {
        assert_eq!(optional_selector("  "), None);
        assert_eq!(optional_selector(" ledger "), Some("ledger".into()));
    }

    #[test]
    fn activity_is_bounded_by_record_count_and_unicode_characters() {
        let mut activity = VecDeque::new();
        for index in 0..300 {
            push_activity(&mut activity, index.to_string());
        }
        assert_eq!(activity.len(), 256);
        assert_eq!(activity.front().unwrap().text, "44");
        push_activity(&mut activity, "界".repeat(5000));
        assert_eq!(activity.back().unwrap().text.chars().count(), 4096);
        push_activity(&mut activity, "Data · Éclair".into());
        let entry = activity.back().unwrap();
        assert!(entry.matches(""));
        assert!(entry.lowercase.get().is_none());
        assert!(entry.matches("éclair"));
        assert!(!entry.matches("block"));
    }

    pub(super) fn observation_context() -> ManagedContext {
        // Public metadata only; these controls never construct a signer, native worker or receipt.
        ManagedContext {
            name: "local".into(),
            chain_id: "original-chain".into(),
            network_id: "original-network".into(),
            account_id: "original-account".into(),
            dataspace_id: 0,
            dataspace_alias: "original".into(),
            torii_url: "http://127.0.0.1:18080".into(),
            client_config: PathBuf::from("original/client.toml"),
        }
    }

    fn observation_status(context: ManagedContext) -> ManagedStatus {
        ManagedStatus {
            context,
            phase: ManagedPhase::Stopped,
            running_peers: 0,
            failure: None,
            validators: Vec::new(),
        }
    }

    fn observation_attachment(local: ManagedStatus) -> UiResult<Option<ManagedDataspaceStatus>> {
        Ok(Some(ManagedDataspaceStatus {
            local,
            attachment: ManagedAttachmentStatus {
                network: "installed".into(),
                stage: ManagedAttachmentPhase::Connecting,
                wallet_status: None,
                local_successor: None,
                parent_confirmed: None,
                failure: None,
            },
        }))
    }

    #[test]
    fn selection_observation_refuses_recreated_names_and_mixed_local_generations() {
        let original = observation_context();
        let original_status = observation_status(original.clone());
        for field in [
            "name",
            "chain",
            "network",
            "account",
            "dataspace",
            "alias",
            "endpoint",
            "config",
        ] {
            let mut replacement = original.clone();
            match field {
                "name" => replacement.name.push('x'),
                "chain" => replacement.chain_id.push('x'),
                "network" => replacement.network_id.push('x'),
                "account" => replacement.account_id.push('x'),
                "dataspace" => replacement.dataspace_id += 1,
                "alias" => replacement.dataspace_alias.push('x'),
                "endpoint" => replacement.torii_url.push('x'),
                _ => replacement.client_config.push("replacement"),
            }
            let replacement_status = observation_status(replacement);
            // The status read and parent read can each cross a reset independently. Neither
            // the same name nor matching the other read grants the captured authority anew.
            for (status, attachment) in [
                (replacement_status.clone(), Ok(None)),
                (
                    replacement_status.clone(),
                    observation_attachment(original_status.clone()),
                ),
                (
                    original_status.clone(),
                    observation_attachment(replacement_status.clone()),
                ),
                (
                    replacement_status.clone(),
                    observation_attachment(replacement_status.clone()),
                ),
            ] {
                assert_eq!(
                    validate_selection_observation(&original, &status, &attachment).unwrap_err(),
                    "Selected network was replaced; select it again.",
                    "{field}"
                );
            }
        }
    }

    #[test]
    fn selection_observation_accepts_matching_stopped_and_unavailable_parent_states() {
        let original = observation_context();
        for phase in [
            ManagedPhase::Ready,
            ManagedPhase::Starting,
            ManagedPhase::Stopped,
            ManagedPhase::Failed,
        ] {
            let mut status = observation_status(original.clone());
            status.phase = phase;
            for attachment in [
                Ok(None),
                observation_attachment(status.clone()),
                Err("parent observation unavailable".into()),
            ] {
                validate_selection_observation(&original, &status, &attachment).unwrap();
            }
        }
        // An explicit Open/Select captures the replacement first, so matching reads for that
        // newly chosen identity remain valid; the guard does not pin one authority forever.
        let mut replacement = original;
        replacement.network_id = "explicitly-selected-replacement".into();
        let status = observation_status(replacement.clone());
        validate_selection_observation(
            &replacement,
            &status,
            &observation_attachment(status.clone()),
        )
        .unwrap();
    }

    #[test]
    fn automatic_selection_requires_the_current_complete_generation() {
        let current = PreparedLocalnet {
            service_profile: Default::default(),
            context: observation_context(),
            peers: Vec::new(),
        };
        validate_retained_selection(Some(&current), &current).unwrap();
        assert!(validate_retained_selection(None, &current).is_err());
        let mut replacement = current.clone();
        replacement.context.network_id = "recreated-network".into();
        assert_eq!(replacement.context.name, current.context.name);
        assert!(validate_retained_selection(Some(&current), &replacement).is_err());
        // After explicit selection, subsequent observations of the newly chosen generation
        // are accepted. The automatic path cannot itself make that transition.
        validate_retained_selection(Some(&replacement), &replacement).unwrap();
    }

    #[test]
    fn automatic_withdrawal_preserves_completed_operations_and_clears_live_observations() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.logs = "stale validator observation".into();
        push_activity(&mut desktop.activity, "stale event".into());
        desktop.peer = 3;
        desktop.reset_intent = true;
        desktop.receipt = Some("original deployment receipt".into());
        desktop.notice = Some("original completion".into());
        desktop.publication.operation_id = "original operation".into();
        desktop.publication_output = Some(PublicationOutput {
            exit_code: 7,
            stdout: "original publication output".into(),
            stderr: "original pending diagnostic".into(),
        });
        // The same preservation owner wraps both automatic install_opened (including its
        // inner selection error) and withdrawal after an outer workspace-observation error.
        desktop.retain_completed_evidence(|desktop| {
            desktop.clear_network();
            desktop.error = Some("selected generation was replaced".into());
        });
        desktop.withdraw_observed_network();
        assert!(desktop.selected.is_none());
        assert!(desktop.logs.is_empty());
        assert!(desktop.activity.is_empty());
        assert_eq!(desktop.peer, 0);
        assert!(!desktop.reset_intent);
        assert_eq!(
            desktop.receipt.as_deref(),
            Some("original deployment receipt")
        );
        assert_eq!(desktop.notice.as_deref(), Some("original completion"));
        assert_eq!(
            desktop.error.as_deref(),
            Some("selected generation was replaced")
        );
        assert_eq!(desktop.publication.operation_id, "original operation");
        let output = desktop.publication_output.as_ref().unwrap();
        assert_eq!(output.exit_code, 7);
        assert_eq!(output.stdout, "original publication output");
        assert_eq!(output.stderr, "original pending diagnostic");
    }

    #[test]
    fn deployment_refresh_failure_retains_earlier_publication_evidence() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        desktop.publication.operation_id = "original publication".into();
        desktop.publication_output = Some(PublicationOutput {
            exit_code: 0,
            stdout: "original publication output".into(),
            stderr: String::new(),
        });
        desktop
            .sender
            .send((
                desktop.epoch,
                Message::Deployed {
                    prefill: None,
                    result: Ok("new verified deployment receipt".into()),
                    refreshed: Err("captured workspace unavailable".into()),
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(!desktop.busy);
        assert_eq!(
            desktop.receipt.as_deref(),
            Some("new verified deployment receipt")
        );
        assert_eq!(desktop.publication.operation_id, "original publication");
        assert_eq!(
            desktop.publication_output.as_ref().unwrap().stdout,
            "original publication output"
        );
        assert!(
            desktop
                .notice
                .as_deref()
                .unwrap()
                .contains("Deployment applied")
        );
    }

    #[test]
    fn stale_selection_observation_cannot_erase_current_evidence_or_finish_work() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.epoch = 2;
        desktop.busy = true;
        desktop.logs = "current logs".into();
        desktop.receipt = Some("current verified deployment receipt".into());
        desktop.notice = Some("current completion".into());
        desktop.error = Some("current observation diagnostic".into());
        desktop.publication.operation_id = "current operation".into();
        desktop.publication_output = Some(PublicationOutput {
            exit_code: 0,
            stdout: "current publication output".into(),
            stderr: String::new(),
        });
        desktop
            .sender
            .send((
                1,
                Message::SelectionObserved(Err("old generation was replaced".into())),
            ))
            .unwrap();
        desktop.poll();
        assert!(desktop.busy);
        assert_eq!(desktop.epoch, 2);
        assert_eq!(desktop.logs, "current logs");
        assert_eq!(
            desktop.receipt.as_deref(),
            Some("current verified deployment receipt")
        );
        assert_eq!(desktop.notice.as_deref(), Some("current completion"));
        assert_eq!(
            desktop.error.as_deref(),
            Some("current observation diagnostic")
        );
        assert_eq!(desktop.publication.operation_id, "current operation");
        assert_eq!(
            desktop.publication_output.as_ref().unwrap().stdout,
            "current publication output"
        );
    }

    #[test]
    fn stale_context_results_are_ignored_and_their_review_is_cancelled() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.epoch = 2;
        desktop.logs = "current context".into();
        desktop
            .sender
            .send((1, Message::Logs(Ok("stale context".into()))))
            .unwrap();
        let (decision, answer) = mpsc::channel();
        desktop
            .sender
            .send((
                1,
                Message::Review {
                    summary: Vec::new(),
                    evidence: "old fees".into(),
                    decision,
                },
            ))
            .unwrap();
        desktop.poll();
        assert_eq!(desktop.logs, "current context");
        assert!(desktop.review.is_none());
        assert!(answer.recv().is_err());
    }

    #[test]
    fn closing_desktop_with_pending_review_cancels_without_approval() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.busy = true;
        let (decision, answer) = mpsc::channel();
        desktop
            .sender
            .send((
                0,
                Message::Review {
                    summary: Vec::new(),
                    evidence: "quoted fees".into(),
                    decision,
                },
            ))
            .unwrap();
        desktop.poll();
        assert!(desktop.busy);
        assert_eq!(desktop.review.as_ref().unwrap().evidence, "quoted fees");
        drop(desktop);
        assert!(answer.recv().is_err());
    }

    #[test]
    fn activity_clear_filters_restores_existing_events() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        push_activity(&mut desktop.activity, "Data · Éclair".into());
        desktop.activity_filter = "missing".into();
        desktop.activity_kind = ledger::ActivityKind::Block;
        let context = egui::Context::default();
        let mut draw = |ui: &mut egui::Ui| desktop.activity(ui);
        click_label(&context, "Clear filters", &mut draw);
        let output = render_frame(&context, Vec::new(), &mut draw);
        assert!(text_position(&output, "Data · Éclair").is_some());
        assert!(text_position(&output, "Clear filters").is_none());
    }

    #[test]
    fn every_empty_workspace_view_renders_without_starting_network_or_signer() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        let context = egui::Context::default();
        for view in View::ALL {
            let output = run_headless_frame(&context, egui::RawInput::default(), |context| {
                egui::CentralPanel::default().show(context, |ui| match view {
                    View::Home => desktop.home(ui),
                    View::Accounts => desktop.accounts(ui),
                    View::Blocks => desktop.blocks(ui),
                    View::Activity => desktop.activity(ui),
                    View::State => desktop.state(ui),
                    View::Composer => desktop.composer(ui),
                    View::Transactions => desktop.transactions(ui),
                    View::Contracts => desktop.contracts(ui),
                    View::Proofs => desktop.proofs(ui),
                    View::Packages => desktop.packages(ui),
                    View::Endpoints => desktop.endpoints(ui),
                    View::Logs => desktop.logs(ui),
                });
            });
            assert!(!output.shapes.is_empty());
            assert!(!desktop.busy);
            assert!(desktop.workspace.is_none());
            assert!(desktop.selected.is_none());
        }
    }

    #[test]
    fn stream_lag_is_visible_and_draining_is_bounded() {
        let (sender, receiver) = tokio::sync::broadcast::channel(2);
        let mut receiver = receiver.into();
        for index in 0..10 {
            sender.send(index).unwrap();
        }
        let mut activity = VecDeque::new();
        let mut recorded = Vec::new();
        drain_stream(
            &mut receiver,
            Waker::noop(),
            &mut activity,
            |event| event.to_string(),
            |event, line| {
                recorded.push(*event);
                line.transactions.push(format!("AABB{event}"));
            },
        );
        assert_eq!(recorded.first(), Some(&8));
        assert!(activity.front().unwrap().text.contains("skipped"));
        assert_eq!(activity.back().unwrap().text, "9");
        assert!(activity.back().unwrap().matches("aabb9"));
    }

    fn drop_file(desktop: &mut Desktop, path: PathBuf) {
        #[derive(Debug)]
        struct NativeDrop(PathBuf);

        impl egui::DroppedFile for NativeDrop {
            fn path(&self) -> &std::path::Path {
                &self.0
            }

            fn bytes(&self) -> Result<Vec<u8>, String> {
                std::fs::read(&self.0).map_err(|error| error.to_string())
            }
        }

        let context = egui::Context::default();
        let _ = run_headless_frame(
            &context,
            egui::RawInput {
                dropped_files: vec![std::sync::Arc::new(NativeDrop(path))],
                ..Default::default()
            },
            |context| desktop.show(context),
        );
    }

    #[test]
    fn dropped_contracts_become_deployment_input_without_deploying() {
        let temporary = tempfile::tempdir().unwrap();
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.contract_path = "original.ko".into();
        desktop.contract_alias = "old-alias".into();
        desktop.package = "old-package".into();
        desktop.contract = "old-target".into();
        desktop.auto_approve = true;
        drop_file(&mut desktop, temporary.path().join("notes.txt"));
        assert_eq!(desktop.contract_path, "original.ko");
        assert_eq!(desktop.view, View::Home);
        assert!(desktop.error.as_deref().unwrap().contains("notes.txt"));

        let contract = temporary.path().join("coffee.ko");
        drop_file(&mut desktop, contract.clone());
        assert_eq!(desktop.contract_path, contract.to_str().unwrap());
        assert!(desktop.contract_alias.is_empty());
        assert!(desktop.package.is_empty());
        assert!(desktop.contract.is_empty());
        assert!(!desktop.auto_approve);
        assert_eq!(desktop.view, View::Contracts);
        assert!(!desktop.busy, "dropping never dispatches a deployment");
        assert!(desktop.review.is_none());
    }

    #[test]
    fn dropped_reports_open_proofs_and_sources_always_offer_both_actions() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        let report = proofs::samples::fixture("auction.proof.json");
        drop_file(&mut desktop, report);
        assert_eq!(desktop.view, View::Proofs);
        assert!(desktop.error.is_none());
        assert!(desktop.contract_path.is_empty());

        // Dropping a source prepares the same explicit choice from every tab.
        drop_file(&mut desktop, proofs::samples::fixture("savings.ko"));
        assert_eq!(desktop.view, View::Contracts);
        assert!(desktop.contract_path.ends_with("savings.ko"));
        assert!(!desktop.busy);
        assert!(desktop.review.is_none());

        desktop.view = View::Home;
        drop_file(&mut desktop, proofs::samples::fixture("savings.ko"));
        assert_eq!(desktop.view, View::Contracts);
        assert!(desktop.contract_path.ends_with("savings.ko"));
    }

    #[test]
    fn switching_validators_drops_observations_bound_to_the_previous_one() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.blocks_feed.push_back(ledger::BlockRow {
            height: 3,
            hash: "aa".into(),
            transactions: 1,
            rejected: 0,
            signatures: 4,
            created_ms: 0,
            genesis: false,
            bytes: 10,
            body: None,
        });
        desktop.open_block(3);
        desktop.latest_height = Some(3);
        desktop.ledger_error = Some("original validator observation".into());
        desktop.busy = true;
        desktop.observe_peer(2);
        assert_eq!(desktop.peer, 0, "busy work keeps the observed validator");
        desktop.busy = false;
        desktop.observe_peer(2);
        assert_eq!(desktop.peer, 2);
        assert!(desktop.blocks_feed.is_empty());
        assert!(
            desktop.block_view.is_none(),
            "the opened block came from the old validator"
        );
        assert!(desktop.latest_height.is_none());
        assert!(desktop.ledger.is_none());
        assert!(desktop.ledger_error.is_none());
    }

    #[test]
    fn leaving_an_environment_forgets_generated_keys_and_ledger_observations() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.quick.generated = Some(mochi_core::GeneratedAccount::generate());
        desktop.quick.reveal_key = true;
        desktop.quick.asset = "previous-network-balance".into();
        desktop.quick.recipient = "previous-recipient".into();
        desktop.drafts = "previous-network-draft".into();
        desktop.auto_approve = true;
        desktop.ledger_stale = true;
        desktop.latest_height = Some(9);
        desktop.logs_source = Some(3);
        desktop.endpoint_peer = 3;
        desktop.clear_network();
        assert!(desktop.quick.generated.is_none());
        assert!(!desktop.quick.reveal_key);
        assert!(desktop.quick.asset.is_empty());
        assert!(desktop.quick.recipient.is_empty());
        assert_eq!(desktop.drafts, "[]");
        assert!(!desktop.auto_approve);
        assert!(!desktop.ledger_stale);
        assert!(desktop.latest_height.is_none());
        assert_eq!(desktop.logs_source, None);
        assert_eq!(desktop.endpoint_peer, 0);
    }

    #[test]
    fn submissions_mark_balances_stale_and_background_work_stays_quiet() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.submission = Some(develop::Submission {
            hash: "original".into(),
            outcome: None,
        });
        let revision = desktop.draft_revision;
        desktop.spawn("Working", move || Message::Submitted {
            revision,
            hash: "original".into(),
            result: Ok(SubmissionOutcome::Applied { block_height: 4 }),
        });
        assert!(desktop.busy && desktop.foreground);
        let completion = desktop
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        desktop.sender.send(completion).unwrap();
        desktop.poll();
        assert!(!desktop.busy && !desktop.foreground);
        assert!(desktop.ledger_stale);
        assert_eq!(desktop.notice.as_deref(), Some("Applied in block 4."));
        assert_eq!(
            desktop.submission.as_ref().unwrap().outcome,
            Some(Ok(SubmissionOutcome::Applied { block_height: 4 }))
        );
        assert!(
            desktop.reveal_review,
            "the settled review scrolls into view"
        );
        desktop.spawn_task(|| Message::Logs(Ok("background".into())));
        assert!(desktop.busy && !desktop.foreground);
    }

    #[test]
    fn rejections_settle_on_the_review_card_without_a_banner_and_ignore_other_hashes() {
        let mut desktop = Desktop::model(PathBuf::from("unused"));
        desktop.submission = Some(develop::Submission {
            hash: "original".into(),
            outcome: None,
        });
        let rejected = SubmissionOutcome::Rejected {
            reason: "Validation failed: Operation is not permitted: no".into(),
        };
        for (hash, result) in [
            (
                "another",
                Ok(SubmissionOutcome::Applied { block_height: 5 }),
            ),
            ("original", Ok(rejected.clone())),
        ] {
            desktop
                .sender
                .send((
                    desktop.epoch,
                    Message::Submitted {
                        revision: desktop.draft_revision,
                        hash: hash.into(),
                        result,
                    },
                ))
                .unwrap();
        }
        desktop.poll();
        assert_eq!(
            desktop.submission.as_ref().unwrap().outcome,
            Some(Ok(rejected)),
            "only the original hash settles the review"
        );
        assert!(desktop.ledger_stale, "rejected transactions still pay fees");
        assert!(desktop.error.is_none() && desktop.notice.is_none());
    }
}

#[cfg(test)]
#[path = "gui/publication_tests.rs"]
mod publication_tests;

#[cfg(test)]
#[path = "gui/attachment_tests.rs"]
mod attachment_tests;

#[cfg(test)]
#[path = "gui/preview_tests.rs"]
mod preview_tests;
