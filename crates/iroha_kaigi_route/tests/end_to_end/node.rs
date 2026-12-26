//! A node that certifies the rows of one call and serves them to the people in it.
//!
//! State tree, proofs and certificates are real. The validators' keys are those of the data model's
//! fixture, and requests reach the node without a network.
use crate::{ledger::Ledger, network::now_ms};
use iroha::{
    client::{AccountClient, Client},
    config::Config,
    http::{HttpTransport, Response, TransportFuture, TransportRequest},
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{ExposedPrivateKey, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    kaigi::{
        KaigiId,
        session::{KaigiCallV1, KaigiRosterPageKeyV1, KaigiRosterPageV1},
    },
    runtime::{
        definition::{
            DefinitionDescriptorV1, DefinitionId, ProjectionV1, RootSelectionV1, SchemaV1,
            StorageDescriptorV1, StorageShapeV1,
        },
        keyed_state::profile_id,
    },
    sumeragi_finality::{
        KeyedStateRowV1, KeyedStateRowsV1, SelectedStateSchemaV1, VerifiedSumeragiBlock,
        keyed_state::{KeyedStateTreeV1, StateKeyV1},
        test_fixtures::NativeFinalityFixture,
    },
};
use norito::{NoritoSchema, codec::Encode};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write as _,
    sync::{Arc, Mutex},
};

const CALLS: &str = "world.kaigi_calls";
const PAGES: &str = "world.kaigi_roster_pages";

fn codec<T: NoritoSchema>() -> SchemaV1 {
    SchemaV1::Codec(format!(
        "norito:{}@{}.{}.{}",
        norito::schema::identity::nominal_name::<T>(),
        norito::core::VERSION_MAJOR,
        norito::core::VERSION_MINOR,
        norito::core::default_encode_flags(),
    ))
}

/// The two tables that a member reads.
fn schema() -> SelectedStateSchemaV1 {
    let definitions: BTreeMap<_, _> = [
        (CALLS, codec::<KaigiId>(), codec::<KaigiCallV1>()),
        (
            PAGES,
            codec::<KaigiRosterPageKeyV1>(),
            codec::<KaigiRosterPageV1>(),
        ),
    ]
    .into_iter()
    .map(|(namespace, key, value)| {
        let descriptor = DefinitionDescriptorV1::Storage(StorageDescriptorV1 {
            namespace: namespace.into(),
            shape: StorageShapeV1::Table { key },
            value,
            initial: None,
            invariants: [1; 32],
            projection: ProjectionV1::BareNorito,
        });
        (descriptor.id().expect("definition"), descriptor)
    })
    .collect();
    let selection = RootSelectionV1 {
        kernel: DefinitionId([1; 32]),
        commitment_profile: profile_id(),
        services_profile: DefinitionId([2; 32]),
        installed_storage: definitions.keys().copied().collect(),
        active: Vec::new(),
        bindings: Vec::new(),
        restrictions: Vec::new(),
        completion_closures: Vec::new(),
    };
    SelectedStateSchemaV1::from_selection(&selection, &definitions).expect("schema")
}

/// A verified block, as an application's own finality source hands it over.
#[derive(Clone)]
pub(crate) struct Block {
    pub(crate) block: Arc<VerifiedSumeragiBlock>,
    pub(crate) schema: Arc<SelectedStateSchemaV1>,
}

/// The proven rows at the node's own height.
struct Served {
    readers: BTreeSet<AccountId>,
    state: KeyedStateRowsV1,
}

pub(crate) struct Node {
    chain: Box<NativeFinalityFixture>,
    pub(crate) created_at_ms: u64,
    schema: Arc<SelectedStateSchemaV1>,
    served: Arc<Mutex<Option<Served>>>,
}

impl Node {
    /// Start a chain now. The call's host counts its time against the clock on the wall.
    pub(crate) fn start(chain: &str) -> Self {
        let created_at_ms = now_ms();
        Self {
            chain: Box::new(NativeFinalityFixture::start_at(chain, created_at_ms)),
            created_at_ms,
            schema: Arc::new(schema()),
            served: Arc::default(),
        }
    }

    pub(crate) fn network_id(&self) -> NetworkId {
        self.chain.network_id()
    }

    /// Certify the call's present rows in the next block, and serve them from now on.
    #[inline(never)]
    pub(crate) fn certify(&mut self, ledger: &Ledger) -> Block {
        let key = |table: &str, key: Vec<u8>| StateKeyV1 {
            table: table.into(),
            key,
        };
        let call = key(CALLS, ledger.call.id.encode());
        let page = KaigiRosterPageKeyV1 {
            call: ledger.call.id.clone(),
            page: 0,
        };
        let page = key(PAGES, page.encode());
        let mut tree = KeyedStateTreeV1::new(
            self.schema.digest(),
            &AllocationBudget::new(4 * 1024 * 1024),
        );
        tree.replace(&call, Some(&ledger.call.encode()))
            .expect("the call's row");
        // The ledger keeps no empty page.
        if !ledger.page.seats.is_empty() {
            tree.replace(&page, Some(&ledger.page.encode()))
                .expect("the roster's row");
        }
        let block = self
            .chain
            .block_with_submitted_work(self.chain.next_header());
        let certificate = self.chain.certify_with_world_root(block, tree.root());
        let block = self
            .chain
            .verifier()
            .verify_retained_decision(&certificate)
            .expect("a certified block");
        let prove = |position: StateKeyV1| KeyedStateRowV1 {
            value: tree.get(&position).map(<[u8]>::to_vec),
            witness: tree.prove(&position).expect("a proof"),
            position,
        };
        let seats = ledger.page.seats.iter().map(|seat| seat.owner.clone());
        *self.served.lock().expect("rows") = Some(Served {
            readers: seats
                .chain(ledger.former.iter().cloned())
                .chain([ledger.call.host.clone()])
                .collect(),
            state: KeyedStateRowsV1 {
                height: block.height(),
                block_hash: block.header().hash(),
                schema_hash: self.schema.digest(),
                rows: vec![prove(call), prove(page)],
            },
        });
        Block {
            block: Arc::new(block),
            schema: Arc::clone(&self.schema),
        }
    }

    /// The SDK's client of one account.
    pub(crate) fn client(&self, account: &KeyPair) -> AccountClient {
        let config = format!(
            r#"
            chain = "{chain}"
            network_id = "{network}"
            torii_url = "http://127.0.0.1:8080/"

            [account]
            chain_discriminant = 753
            public_key = "{public}"
            private_key = "{private}"
            "#,
            chain = self.chain.chain_id(),
            network = self.chain.network_id(),
            public = account.public_key(),
            private = ExposedPrivateKey(account.private_key().clone()),
        );
        let mut file = tempfile::NamedTempFile::new().expect("private file");
        file.write_all(config.as_bytes()).expect("configuration");
        Client::builder(Config::load_file(file.path()).expect("client configuration"))
            .http_transport(Arc::new(Connection {
                served: Arc::clone(&self.served),
                reader: AccountId::new(account.public_key().clone()),
            }))
            .build()
            .expect("client")
            .account_client()
            .expect("account client")
    }
}

/// One account's requests to the node.
struct Connection {
    served: Arc<Mutex<Option<Served>>>,
    reader: AccountId,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Connection").finish_non_exhaustive()
    }
}

impl Connection {
    fn answer(&self, request: &TransportRequest) -> (u16, Vec<u8>) {
        assert!(
            request
                .headers
                .iter()
                .any(|(name, _)| name.as_str() == "x-iroha-signature"),
            "the member signs its reads"
        );
        let served = self.served.lock().expect("rows");
        let served = served.as_ref().expect("a certified block");
        let height = request
            .url
            .path_segments()
            .and_then(|mut path| path.next_back());
        if height != Some(served.state.height.to_string().as_str()) {
            return (503, Vec::new());
        }
        if !served.readers.contains(&self.reader) {
            return (403, Vec::new());
        }
        // The two tables have one row each. The reader names the header, or the header and the page.
        let selection = std::str::from_utf8(&request.body).expect("JSON");
        let mut answer = served.state.clone();
        answer
            .rows
            .retain(|row| selection.contains(row.position.table.as_str()));
        (200, norito::encode_canonical(&answer).expect("rows"))
    }
}

impl HttpTransport for Connection {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        eyre::bail!("certified reads are asynchronous")
    }

    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        let (status, body) = self.answer(&request);
        let response = Response::builder()
            .status(status)
            .header("content-type", "application/x-norito")
            .body(body)
            .expect("response");
        Box::pin(std::future::ready(Ok(response)))
    }
}
