import Iroha.Isi.Witness.EscrowNative
import Iroha.Isi.Witness.VpnString

/-! Success witnesses of the three VPN lease instructions on the composed numeric world.

Operator 3 (holding `CanIssueSoranetVpnQuote`) quotes client 1 a one-hour lease of asset 0 on tunnel
slot 5, with a fee of ten whole units and tariffs of one unit per minute and per MiB of ingress. The
opening creates custody account 2 and moves the ten units into it. The settlement presents a receipt
and voucher of two minutes and one MiB, so three units go to the operator and seven return to the
client. The refund returns all ten units after the grace period.

Addresses are rendered as ordinary dotted quads; the IPv6 rendering, the identifiers, the encodings
and the signature checks are concrete stand-ins for opaque parameters. The programs are evaluated
through the equal kernel-evaluable variants of `VpnString`. -/

namespace Iroha.Isi.Witness.Vpn
open Iroha.Isi.Custody Iroha.Isi.Custody.Vpn

def client : AccountId := ⟨1⟩
def vault : AccountId := ⟨2⟩
def operator : AccountId := ⟨3⟩
def xor : AssetDefId := ⟨0⟩
/-- One whole unit. -/
def one : Nat := 10 ^ 28

def quad (n : Nat) : String :=
  toString (n / 2 ^ 24) ++ "." ++ toString (n / 2 ^ 16 % 256) ++ "." ++ toString (n / 256 % 256) ++
    "." ++ toString (n % 256)

def formatIP : IP → String
  | .v4 x => quad x.toNat
  | .v6 x => "fd53:7261:7374::" ++ toString (x.val % 2 ^ 16)

def parseIP (s : String) : Option IP :=
  if s = "1.1.1.1" then some (.v4 0x01010101)
  else if s = "10.8.0.0" then some (.v4 0x0a080000)
  else if s = "192.168.0.0" then some (.v4 0xc0a80000)
  else none

def crypto : Crypto where
  parseIP := parseIP
  formatIP := formatIP
  assetLabel _ := "xor#sora"
  xorId := xor
  leaseId n q a := 1000 * n + 10 * q + a.id
  sessionId n q a s := 2000 * n + 10 * q + a.id + s.toNat
  custody _ _ _ := vault
  validMlDsa k := k == 12
  edKey k := k == 31
  operatorKey a := if a = operator then some 31 else none
  verifyQuoteSig q := q.sigBytes == List.replicate 64 7
  encodedSize _ := 900
  verifyReceipt r := r.signature == 41
  verifyVoucher v := v.signature == 42
  hashAccount a session := a.id + session + 500
  hashReceipt r := r.session + 600
  hashVoucher v := v.session + 700
  hashTariff t := t.fee % 1000 + 800

def tariff : Tariff := ⟨10 * one, one, one, 0⟩

def policy : Policy where
  exitClass := 1
  endpoint := "/dns4/relay.example/udp/443/quic"
  relay := 11
  mldsa := 12
  descriptor := 13
  tlsName := "relay.example"
  spki := 14
  certificate := 15
  directory := 16
  trustUntil := 10000000
  leaseSecs := 3600
  meter := "vpn-meter-v1"
  feeLabel := "xor#sora"
  escrow := vault
  pushes := ["10.8.0.0/16"]
  excluded := ["192.168.0.0/16"]
  dns := ["1.1.1.1"]
  tunnels := ["10.208.0.22/30", "fd53:7261:7374::22/126"]
  mtu := 1280
  flowBits := 24
  padding := 64

def quote : Quote where
  network := 1
  quoteId := 9
  lease := 1091
  session := 2096
  client := client
  operator := operator
  key := 31
  asset := xor
  tariff := tariff
  policy := policy
  slot := 5
  starts := 1000
  expires := 3601000
  grace := 60000
  sigBytes := List.replicate 64 7

theorem quote_static : staticOK' crypto.toCodec quote = true := by decide +kernel

def ctx : Context where
  crypto := crypto
  kernel := ⟨fun _ _ _ => none, fun _ _ _ _ => false⟩
  network := 1
  now := 0
  txHash := some 77
  encodeBinding _ := some [1]
  allowedAlgorithms := some [1, 2]
  ed25519 := 1

def codec : Full.Codec := Iroha.Isi.Witness.Escrow.codec

def numeric (now : UInt64) (vpn : List (AssetDefId × AccountId)) : Asset.Numeric.State :=
  let n := numericBig now
  {n with custody := {n.custody with vpn := vpn}}

def ledger (holder : AccountId) (accounts : List AccountId) : Ledger where
  spec _ := some ⟨none⟩
  bal k := if k = ⟨holder, xor, .global⟩ then some (10 * one) else none
  supply d := if d = xor then 10 * one else 0
  account a := accounts.contains a

def authz : Authz :=
  ⟨fun a => if a = operator then [issuerPerm] else [], fun _ => [], fun _ => none⟩

def empty : Vpn.State := ⟨fun _ => none, fun _ => none, fun _ => none, fun _ => none⟩

/-- Before the opening: the client holds the fee and the custody account does not exist yet. -/
def unopened : World Full.Tables :=
  ⟨ledger client [client, operator], authz, ⟨empty, numeric 2000 []⟩⟩

theorem open'_succeeds : (openLease' codec ctx client quote).succeeds unopened = true := by
  decide +kernel

theorem open_succeeds : (Full.openLease codec ctx client quote).succeeds unopened = true := by
  rw [← openLease'_eq]; exact open'_succeeds
witness "iroha.instruction.v1::vpn::OpenVpnLeaseEscrow" := open_succeeds

/-- The row that the opening publishes at time 2000, with its two indexes. -/
def row : Record := openRecord quote vault 77 2000
def active : Vpn.State :=
  ⟨fun i => if i = 1091 then some row else none, fun a => if a = client then some 1091 else none,
    fun s => if s = 5 then some 1091 else none, fun _ => none⟩

def opened (now : UInt64) : World Full.Tables :=
  ⟨ledger vault [client, vault, operator], authz, ⟨active, numeric now [(xor, vault)]⟩⟩

/-- Two minutes and one MiB, reported by the relay and bounded by the client's voucher. -/
def voucher : Voucher := ⟨2096, 9, 11, 1, 1048576, 0, 120000, 123000, 31, 42⟩
def receipt : Receipt :=
  ⟨2096, 9, 77, 2597, 11, 1048576, 0, 0, 120, 3000, 123000, 1, 800, 3 * one, 1, 2796, 41⟩

theorem settle'_succeeds :
    (settle' codec ctx operator 1091 receipt voucher).succeeds (opened 130000) = true := by
  decide +kernel

theorem settle_succeeds :
    (Full.settle codec ctx operator 1091 receipt voucher).succeeds (opened 130000) = true := by
  rw [← settle'_eq]; exact settle'_succeeds
witness "iroha.instruction.v1::vpn::SettleVpnLease" := settle_succeeds

/-- Anyone (here account 8) returns the fee to the client once the grace period has passed. -/
theorem refund'_succeeds :
    (refund' codec ctx ⟨8⟩ 1091).succeeds (opened 3661000) = true := by
  decide +kernel

theorem refund_succeeds : (Full.refund codec ctx ⟨8⟩ 1091).succeeds (opened 3661000) = true := by
  rw [← refund'_eq]; exact refund'_succeeds
witness "iroha.instruction.v1::vpn::RefundExpiredVpnLease" := refund_succeeds

end Iroha.Isi.Witness.Vpn
