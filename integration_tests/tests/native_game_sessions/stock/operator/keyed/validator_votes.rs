// Transport only. Each validator authenticates its own quorum and publishes
// its own decision. No access to signing material is needed after construction.
struct VoteRelay {
    archives: Vec<PrivateDirectory>,
    replicas: Vec<[PrivateDirectory; 3]>,
}

impl VoteRelay {
    fn new(roots: &[PrivateDirectory]) -> Result<Self> {
        ensure!(roots.len() == 4, "expected four vote publishers");
        let mut archives = Vec::with_capacity(4);
        let mut replicas = Vec::with_capacity(4);
        for root in roots {
            archives.push(root.open_child("export")?.open_child("archive")?);
            let inbound = root.open_child("replicas")?;
            replicas.push([
                inbound.open_child("0")?,
                inbound.open_child("1")?,
                inbound.open_child("2")?,
            ]);
        }
        Ok(Self { archives, replicas })
    }

    // The publisher can write a local vote and a decision in one step. Check
    // the decision first, then deliver the votes even on the last poll. If the
    // decision appears during delivery we will repeat this height on the next
    // poll. Other publishers may still need that last vote to advance.
    fn poll_decision(&self, at: u64, decision: &std::path::Path) -> Result<bool> {
        let decided = decision.try_exists()?;
        self.relay(at)?;
        Ok(decided)
    }

    // Retry only the next height the local verifier needs. Each destination
    // numbers the other three publishers in roster order, skipping itself.
    fn relay(&self, at: u64) -> Result<()> {
        ensure!(at >= 2, "no vote before the first successor");
        let name = format!("vote-{at:020}.norito");
        for (source, archive) in self.archives.iter().enumerate() {
            let Some(vote) = archive.read_optional(&name, MAX_VOTE_BYTES)? else {
                continue;
            };
            ensure!(!vote.is_empty(), "empty public vote");
            for (target, slots) in self.replicas.iter().enumerate() {
                if source == target {
                    continue;
                }
                let slot = &slots[if source < target { source } else { source - 1 }];
                match slot.read_optional(&name, MAX_VOTE_BYTES)? {
                    Some(previous) => ensure!(
                        previous.as_slice() == vote.as_slice(),
                        "conflicting public vote in pinned replica"
                    ),
                    None => slot.write_atomic(&name, vote.as_slice(), PublishMode::CreateNew)?,
                }
            }
        }
        Ok(())
    }
}
