//! A registered recipient's first public payment loses its APNs acknowledgement.
//! The original validator must recover the same job without any new traffic on chain.

use super::{AccountId, Duration, Network, notification};
use eyre::{Result, ensure, eyre};
use iroha::client::VerifiedPaymentReceipt;
use iroha_data_model::isi::RegisterBox;
use norito::json::Value;
use std::{fs, path::PathBuf, time::Instant};
use tokio::{
    io::AsyncWriteExt as _,
    net::{TcpListener, TcpStream},
    runtime::Runtime,
};

pub(super) struct Provider {
    root: PathBuf,
    listener: TcpListener,
    registration: Option<Value>,
    payment: Value,
    cursor: Value,
}

impl Provider {
    pub(super) fn new(
        network: &Network,
        root: PathBuf,
        listener: TcpListener,
        recipient: &AccountId,
        receipt: &VerifiedPaymentReceipt,
    ) -> Result<Self> {
        // Native H1 becomes readable together with H2. The two separate jobs
        // may be dispatched in either order. Authenticate both independently.
        let mut registration = None;
        for tx in network.genesis().0.external_transactions() {
            for (index, instruction) in tx.instructions().explicit_instructions().enumerate() {
                if matches!(instruction.as_any().downcast_ref::<RegisterBox>(),
                    Some(RegisterBox::Account(row)) if &row.object.id == recipient)
                {
                    ensure!(registration.is_none(), "duplicate recipient registration");
                    registration = Some(norito::json!({
                        "aps": {"content-available": 1},
                        "iroha": {
                            "account_id": (recipient.to_string()),
                            "activity_kind": "Register",
                            "direction": "affected",
                            "tx_hash": (tx.hash_as_entrypoint().to_string()),
                            "block_height": "1",
                            "instruction_index": (index.to_string())
                        }
                    }));
                }
            }
        }
        ensure!(registration.is_some(), "missing genesis recipient");
        let settlement = receipt.settlement();
        ensure!(settlement.block_height == 2);
        Ok(Self {
            root,
            listener,
            registration,
            payment: notification::incoming(recipient, receipt.evidence().entrypoint().hash(), 2),
            cursor: norito::json!({
                "version": 1,
                "height": 2,
                "block_hash": (settlement.block_hash)
            }),
        })
    }

    fn check_cursor(&self) -> Result<()> {
        ensure!(
            notification::read_record(&self.root.join("applied-block-cursor.json"), 1024)?
                == self.cursor,
            "payment delivery requires the exact published H2 cursor"
        );
        Ok(())
    }

    async fn receive(&self) -> Result<(TcpStream, Value)> {
        tokio::time::timeout(Duration::from_secs(60), async {
            let (mut stream, remote) = self.listener.accept().await?;
            ensure!(remote.ip().is_loopback());
            let body = notification::read_body(&mut stream).await?;
            self.check_cursor()?;
            Ok((stream, body))
        })
        .await?
    }

    pub(super) async fn accept_payment(&mut self) -> Result<TcpStream> {
        let (mut stream, body) = self.receive().await?;
        if body == self.payment {
            return Ok(stream);
        }
        ensure!(
            self.registration.take() == Some(body),
            "unexpected activity before payment"
        );
        stream.write_all(notification::SUCCESS).await?;
        let (stream, body) = self.receive().await?;
        ensure!(body == self.payment, "expected the paid activity");
        Ok(stream)
    }

    /// Inspect only after every original process has exited. A registration is
    /// local to the owning voter, even when its public payment is visible to all.
    pub(super) fn stopped(&self, network: &Network) -> Result<(PathBuf, Value)> {
        self.check_cursor()?;
        let mut fingerprint = None;
        for (index, peer) in network.validators().iter().enumerate() {
            let devices = peer.kura_store_dir().join("torii/push/devices");
            let records = if devices.try_exists()? {
                fs::read_dir(devices)?
                    .take(2)
                    .collect::<std::io::Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            ensure!(
                records.len() == usize::from(index == 2),
                "wrong local registration count on validator {index}"
            );
            if let [entry] = records.as_slice() {
                ensure!(
                    entry.file_type()?.is_file(),
                    "expected a direct device record"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    ensure!(
                        entry.metadata()?.permissions().mode() & 0o077 == 0,
                        "device record is accessible outside its owner"
                    );
                }
                let device = notification::read_record(&entry.path(), 64 * 1024)?;
                ensure!(
                    device.get("account_id") == self.payment["iroha"].get("account_id")
                        && device.get("platform").and_then(Value::as_str) == Some("APNS"),
                    "wrong device owner or platform"
                );
                fingerprint = device
                    .get("token_fingerprint")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
        }
        // APNs encodes these two fields as strings while Torii stores numbers.
        let mut payload = self.payment["iroha"].clone();
        *payload.get_mut("block_height").expect("expected height") = Value::from(2_u64);
        *payload
            .get_mut("instruction_index")
            .expect("expected index") = Value::from(0_u64);
        let mut payment = None;
        let mut count = 0;
        for entry in fs::read_dir(self.root.join("queue"))?.take(3) {
            let path = entry?.path();
            let job = notification::read_record(&path, 16 * 1024)?;
            count += 1;
            if job
                .get("payload")
                .and_then(|p| p.get("block_height"))
                .and_then(Value::as_u64)
                == Some(2)
            {
                ensure!(
                    payment.is_none()
                        && job.get("target_platform").and_then(Value::as_str) == Some("APNS")
                        && fingerprint.is_some()
                        && job.get("token_fingerprint").and_then(Value::as_str)
                            == fingerprint.as_deref()
                        && job.get("account_id") == payload.get("account_id")
                        && job.get("payload") == Some(&payload)
                        && job.get("attempts").and_then(Value::as_u64) == Some(0),
                    "expected exactly the interrupted payment delivery"
                );
                payment = Some((path, job));
            }
        }
        ensure!(count == 1 + usize::from(self.registration.is_some()));
        payment.ok_or_else(|| eyre!("missing durable H2 job"))
    }

    pub(super) fn acknowledge(
        mut self,
        rt: &Runtime,
        pending: &(PathBuf, Value),
        recipient: &AccountId,
        recovered: &VerifiedPaymentReceipt,
    ) -> Result<()> {
        ensure!(
            self.payment
                == notification::incoming(
                    recipient,
                    recovered.evidence().entrypoint().hash(),
                    recovered.settlement().block_height
                )
        );
        rt.block_on(async {
            let mut stream = self.accept_payment().await?;
            ensure!(
                notification::read_record(&pending.0, 16 * 1024)? == pending.1,
                "restart replaced the interrupted payment delivery"
            );
            stream.write_all(notification::SUCCESS).await?;
            if let Some(remaining) = self.registration.take() {
                let (mut stream, body) = self.receive().await?;
                ensure!(body == remaining, "expected only the genesis registration");
                stream.write_all(notification::SUCCESS).await?;
            }
            Ok::<_, eyre::Report>(())
        })?;
        notification::wait_empty(&self.root, Instant::now() + Duration::from_secs(30))?;
        self.check_cursor()
    }
}
