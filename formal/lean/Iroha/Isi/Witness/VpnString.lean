import Iroha.Isi.Custody.VpnCatalog
import Std.Data.String.ToNat

/-! Kernel-evaluable variants of the VPN programs.

A signed VPN quote is checked with `String.splitOn` and `String.toNat?`, which are defined by
well-founded recursion and by iterators that Lean's kernel does not unfold. `split` and `number` are
those two functions on every input (`split_eq`, `number_eq`), but they evaluate by structural
recursion whenever the fuel suffices, respectively whenever the text is the canonical decimal. The
primed programs use them and are equal to the registered models (`..._eq`), so their kernel-checked
success transfers. No model is changed. -/

namespace Iroha.Isi.Witness.Vpn
open Iroha.Isi.Custody Iroha.Isi.Custody.Vpn

/-- `String.splitOnAux` with explicit fuel. -/
def splitFuel : Nat → String → String → String.Pos.Raw → String.Pos.Raw → String.Pos.Raw →
    List String → Option (List String)
  | 0, _, _, _, _, _, _ => none
  | n+1, s, sep, b, i, j, r =>
    if i.atEnd s then some ((b.extract s i)::r).reverse
    else if i.get s == j.get sep then
      if (j.next sep).atEnd sep then
        splitFuel n s sep (i.next s) (i.next s) 0 (b.extract s ((i.next s).unoffsetBy (j.next sep))::r)
      else splitFuel n s sep b (i.next s) (j.next sep) r
    else splitFuel n s sep b ((i.unoffsetBy j).next s) 0 r

theorem splitFuel_eq : ∀ n s sep b i j r o,
    splitFuel n s sep b i j r = some o → s.splitOnAux sep b i j r = o := by
  intro n
  induction n with
  | zero => intro s sep b i j r o h; simp [splitFuel] at h
  | succ n ih =>
    intro s sep b i j r o h
    rw [String.splitOnAux]
    unfold splitFuel at h
    split at h
    · rename_i hc; simp only [hc, if_true]; simpa using h
    · rename_i hc; rw [if_neg hc]
      split at h
      · rename_i hd; rw [if_pos hd]
        dsimp only
        split at h
        · rename_i he; rw [if_pos he]; exact ih _ _ _ _ _ _ _ h
        · rename_i he; rw [if_neg he]; exact ih _ _ _ _ _ _ _ h
      · rename_i hd; rw [if_neg hd]; exact ih _ _ _ _ _ _ _ h

def split (s sep : String) : List String :=
  if sep == "" then [s] else (splitFuel 2000 s sep 0 0 0 []).getD (s.splitOn sep)

theorem split_eq (s sep : String) : split s sep = s.splitOn sep := by
  unfold split
  by_cases h : (sep == "") = true
  · simp [h, String.splitOn]
  · rw [if_neg h]
    cases hf : splitFuel 2000 s sep 0 0 0 [] with
    | none => rfl
    | some o =>
      rw [String.splitOn, if_neg h]
      exact (splitFuel_eq _ _ _ _ _ _ _ _ hf).symm

def number (s : String) : Option Nat :=
  let n := s.toList.foldl (fun n c => n * 10 + (c.toNat - 48)) 0
  if s = Nat.repr n then some n else s.toNat?

theorem number_eq (s : String) : number s = s.toNat? := by
  unfold number
  generalize s.toList.foldl (fun n c => n * 10 + (c.toNat - 48)) 0 = n
  dsimp only
  split
  · rename_i h; subst h; simp
  · rfl

/-! ### The static quote checks -/

def dnsName' (c : Codec) (s : String) : Bool :=
  !s.isEmpty && s.utf8ByteSize ≤ 253 && (c.parseIP s).isNone &&
    (split s ".").all fun l => !l.isEmpty && l.utf8ByteSize ≤ 63 &&
      !l.startsWith "-" && !l.endsWith "-" &&
      l.toList.all fun ch => ('a' ≤ ch && ch ≤ 'z') || ('0' ≤ ch && ch ≤ '9') || ch == '-'

def endpoint' (c : Codec) (s : String) : Bool :=
  match split s "/" with
  | ["", proto, host, "udp", port, "quic"] =>
    let hostOK := if ["dns", "dns4", "dns6"].contains proto then dnsName' c host else
      (c.parseIP host).any fun ip => c.formatIP ip == host && ip.isPublic &&
        (match ip with | .v4 _ => proto == "ip4" | .v6 _ => proto == "ip6")
    hostOK && (number port).any fun n => 0 < n && n < 65536 && toString n == port
  | _ => false

def cidr' (c : Codec) (s : String) : Option (IP × Nat) := do
  let [addr,p] := split s "/" | none
  let ip ← c.parseIP addr
  guard (c.formatIP ip == addr)
  let n ← number p
  guard (toString n == p && n ≤ ip.width && ip.raw % 2^(ip.width-n) == 0)
  return (ip,n)

def routes' (c : Codec) (xs : List String) (minItems : Nat) : Option (List (IP × Nat)) := do
  guard (listBound xs minItems 64 128)
  let parsed ← xs.mapM (cidr' c)
  guard (decide parsed.Nodup)
  return parsed

def policyOK' (c : Codec) (q : Quote) : Bool := Id.run do
  let p := q.policy
  unless p.relay != 0 && c.validMlDsa p.mldsa && p.descriptor != 0 && p.spki != 0 &&
    p.certificate != 0 && p.directory != 0 && bounded p.endpoint 1024 && endpoint' c p.endpoint &&
    bounded p.tlsName 253 && dnsName' c p.tlsName && bounded p.meter 128 do return false
  let some ps := routes' c p.pushes 1 | return false
  let some es := routes' c p.excluded 0 | return false
  return dnsList c p.dns && !ps.any es.contains && p.flowBits == 24 && p.mtu == 1280 &&
    p.padding != 0 && q.slot.toNat < 2^18 && p.tunnels == clientTunnels c q.slot &&
    p.feeLabel == c.assetLabel q.asset && p.escrow == c.custody q.network q.lease q.asset &&
    q.starts ≤ q.expires && p.leaseSecs.toNat * 1000 < 2^64 &&
    q.expires.toNat - q.starts.toNat == p.leaseSecs.toNat * 1000 && p.leaseSecs != 0 &&
    q.expires ≤ p.trustUntil

def staticOK' (c : Codec) (q : Quote) : Bool :=
  q.sigBytes.length == 64 && q.quoteId != 0 && q.lease != 0 && q.session != 0 &&
    q.lease == c.leaseId q.network q.quoteId q.client &&
    q.session == c.sessionId q.network q.quoteId q.client q.slot &&
    q.grace != 0 && q.expires.toNat + q.grace.toNat < 2^64 && q.asset == c.xorId &&
    q.tariff.fee != 0 && c.edKey q.key && policyOK' c q && c.encodedSize q ≤ 32768

theorem dnsName'_eq : @dnsName' = @dnsName := by
  funext c s; unfold dnsName' dnsName; rw [split_eq]

theorem endpoint'_eq : @endpoint' = @endpoint := by
  funext c s; unfold endpoint' endpoint; simp only [split_eq, number_eq, dnsName'_eq]; rfl

theorem cidr'_eq : @cidr' = @cidr := by
  funext c s; unfold cidr' cidr; simp only [split_eq, number_eq]; rfl

theorem routes'_eq : @routes' = @routes := by
  funext c xs n; unfold routes' routes; rw [cidr'_eq]

theorem policyOK'_eq : @policyOK' = @policyOK := by
  funext c q; unfold policyOK' policyOK; simp only [endpoint'_eq, dnsName'_eq, routes'_eq]; rfl

theorem staticOK'_eq : @staticOK' = @staticOK := by
  funext c q; unfold staticOK' staticOK; rw [policyOK'_eq]

/-! ### The registered programs with the kernel-evaluable checks -/

def quoteProjection' (c : Crypto) (r : Record) : Bool :=
  let q := r.signedQuote
  staticOK' c.toCodec q && verifyQuote c.toCodec q && q.starts ≤ r.opened && r.opened < q.expires &&
    q.grace != 0 && q.expires.toNat + q.grace.toNat < 2^64 &&
    r.lease == q.lease && r.session == q.session && r.quoteId == q.quoteId && r.client == q.client &&
    r.operator == q.operator && r.meteringKey == q.key && r.asset == q.asset && r.fee == q.tariff.fee &&
    r.custody == q.policy.escrow && r.relay == q.policy.relay && r.tariff == q.tariff &&
    r.policy == q.policy && r.slot == q.slot && r.expires == q.expires && r.grace == q.grace

theorem quoteProjection'_eq : @quoteProjection' = @quoteProjection := by
  funext c r; unfold quoteProjection' quoteProjection; rw [staticOK'_eq]

def store' (c : Crypto) (r : Record) : Prog Vpn.State Unit := do
  let w ← view
  require (quoteProjection' c r) .policy
  require (statusProjection c r) .policy
  require (claimsFree w.fam r) .policy
  require ((w.fam.leases r.lease).all (transition · r)) .policy
  setFam (write w.fam r)

theorem store'_eq : @store' = @store := by
  funext c r; unfold store' store; rw [quoteProjection'_eq]

def quoteAdmission' (ctx : Context) (a : AccountId) (q : Quote) : Prog Vpn.State Unit := do
  let c := ctx.crypto.toCodec
  require ((c.operatorKey q.operator).all c.edKey) .policy
  require (staticOK' c q) .malformed
  require (verifyQuote c q) .verification
  let w ← view
  require (w.ledger.account q.operator) .notFound
  requirePerm q.operator issuerPerm
  require (q.network == ctx.network) .policy
  require (q.client == a) .unauthorized
  require (q.starts ≤ ctx.now && ctx.now < q.expires) .policy

theorem quoteAdmission'_eq : @quoteAdmission' = @quoteAdmission := by
  funext ctx a q; unfold quoteAdmission' quoteAdmission; rw [staticOK'_eq]

open Vpn.Full

def publish' (c : Crypto) (r : Record) : Prog Tables Unit := do
  let w ← view
  loc (store' c r)
  setFam (withRow w r).fam

theorem publish'_eq : @publish' = @publish := by
  funext c r; unfold publish' publish; rw [store'_eq]

def refundActive' (c : Full.Codec) (ctx : Context) (a : AccountId) (r : Record) : Prog Tables Unit := do
  require (r.status == .active) .policy
  require (deadline r ≤ ctx.now.toNat) .policy
  batch c ctx .refund r.lease a [refundLeg r]
  publish' ctx.crypto (refundRecord r ctx.now)

theorem refundActive'_eq : @refundActive' = @Full.refundActive := by
  funext c ctx a r; unfold refundActive' Full.refundActive; rw [publish'_eq]

def refund' (c : Full.Codec) (ctx : Context) (a : AccountId) (lease : Nat) : Prog Tables Unit := do
  let w ← view
  let r ← expect (w.fam.localTables.leases lease) .notFound
  refundActive' c (ambient ctx w) a r

theorem refund'_eq : @refund' = @Full.refund := by
  funext c ctx a l; unfold refund' Full.refund; rw [refundActive'_eq]

def settle' (c : Full.Codec) (ctx : Context) (a : AccountId) (lease : Nat) (p : Receipt)
    (v : Voucher) : Prog Tables Unit := do
  let w ← view
  let ctx := ambient ctx w
  let r ← expect (w.fam.localTables.leases lease) .notFound
  require (r.status == .active) .policy
  require (r.operator == a) .unauthorized
  require (ctx.now.toNat < deadline r) .policy
  require (p.ended ≤ ctx.now && v.issued ≤ ctx.now) .policy
  let earned ← expect (verifyEvidence ctx.crypto r p v) .verification
  let rest ← expect (checkedSub r.fee earned) .arithmetic
  batch c ctx .settlement r.lease a (payouts r earned rest)
  publish' ctx.crypto (settleRecord ctx.crypto r p v earned rest ctx.now)

theorem settle'_eq : @settle' = @Full.settle := by
  funext c ctx a l p v; unfold settle' Full.settle; rw [publish'_eq]

def cleanup' (c : Full.Codec) (ctx : Context) (a : AccountId) (which : Vpn.State → Option Nat) :
    Prog Tables Unit := do
  let w ← view
  match which w.fam.localTables with
  | none => pure ()
  | some id =>
    let old ← expect (w.fam.localTables.leases id) .notFound
    refundActive' c ctx a old

theorem cleanup'_eq : @cleanup' = @Full.cleanup := by
  funext c ctx a f; unfold cleanup' Full.cleanup; rw [refundActive'_eq]; rfl

def fund' (c : Full.Codec) (ctx : Context) (a : AccountId) (q : Quote) : Prog Tables Unit := do
  let w ← view
  expectNone (w.fam.localTables.byClient q.client) .policy
  expectNone (w.fam.localTables.bySlot q.slot) .policy
  let tx ← expect ctx.txHash .notFound
  let dst := ctx.crypto.custody q.network q.lease q.asset
  loc (custodyAccount ctx dst)
  batch c ctx .funding q.lease a [⟨a,dst,q.asset,q.tariff.fee⟩]
  publish' ctx.crypto (openRecord q dst tx ctx.now)

theorem fund'_eq : @fund' = @Full.fund := by
  funext c ctx a q; unfold fund' Full.fund; rw [publish'_eq]

def openLease' (c : Full.Codec) (ctx : Context) (a : AccountId) (q : Quote) : Prog Tables Unit := do
  let w ← view
  let ctx := ambient ctx w
  loc (quoteAdmission' ctx a q)
  expectNone (w.fam.localTables.leases q.lease) .alreadyExists
  let sp ← expect (w.ledger.spec q.asset) .notFound
  require (sp.admits q.tariff.fee) .spec
  require (w.ledger.account a) .notFound
  require (w.ledger.account q.operator) .notFound
  let _ ← expect (w.ledger.spec q.asset) .notFound
  cleanup' c ctx a (fun s => s.byClient q.client)
  cleanup' c ctx a (fun s => s.bySlot q.slot)
  fund' c ctx a q

theorem openLease'_eq : @openLease' = @Full.openLease := by
  funext c ctx a q; unfold openLease' Full.openLease
  rw [quoteAdmission'_eq, cleanup'_eq, fund'_eq]

end Iroha.Isi.Witness.Vpn
