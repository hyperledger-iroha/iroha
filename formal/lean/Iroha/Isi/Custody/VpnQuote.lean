import Iroha.Isi.Custody.Checked

/-! Static VPN quote checks. IP parsing and rendering, Norito encoding, signature verification,
and domain-separated hash/key derivations are parameters. CIDR masks, endpoint admission,
text bounds, exclusion sets, slots, durations and scope/authority checks are executable. -/
namespace Iroha.Isi.Custody.Vpn

inductive IP where
  | v4 (bits : UInt32)
  | v6 (bits : Fin (2^128))
  deriving DecidableEq, Inhabited

def IP.width : IP → Nat | .v4 _ => 32 | .v6 _ => 128
def IP.raw : IP → Nat | .v4 x => x.toNat | .v6 x => x.val
def IP.publicV4 (x : Nat) : Bool :=
  let a := x / 2^24
  let b := x / 2^16 % 256
  let c := x / 256 % 256
  !(a == 0 || a == 10 || a == 127 || a ≥ 224 || (a == 169 && b == 254) ||
    (a == 192 && ((b == 0 && (c == 0 || c == 2)) || (b == 88 && c == 99) || b == 168)) ||
    (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100))) ||
    (a == 203 && b == 0 && c == 113) || (a == 100 && 64 ≤ b && b ≤ 127) ||
    (a == 172 && 16 ≤ b && b ≤ 31))

def IP.isPublic : IP → Bool
  | .v4 x => IP.publicV4 x.toNat
  | .v6 v =>
    let x := v.val
    let hi := x / 2^112
    let next := x / 2^96 % 65536
    if x / 2^32 == 0xffff then IP.publicV4 (x % 2^32) else
      hi / 8192 == 1 && hi != 0x2002 && !(hi == 0x2001 && (next ≤ 0x1ff || next == 0xdb8)) &&
        !(hi == 0x3fff && next / 4096 == 0)

def IP.unicastDns (ip : IP) : Bool := match ip with
  | .v4 x => x != 0 && x != 0xffffffff && !(x.toNat / 2^28 == 14)
  | .v6 x => x.val != 0 && x.val / 2^120 != 255

structure Tariff where
  fee : Nat
  time : Nat
  ingress : Nat
  egress : Nat
  deriving DecidableEq, Inhabited

structure Policy where
  exitClass : Nat
  endpoint : String
  relay : Nat
  mldsa : Nat
  descriptor : Nat
  tlsName : String
  spki : Nat
  certificate : Nat
  directory : Nat
  trustUntil : UInt64
  leaseSecs : UInt64
  meter : String
  feeLabel : String
  escrow : AccountId
  pushes : List String
  excluded : List String
  dns : List String
  tunnels : List String
  mtu : UInt64
  flowBits : UInt8
  padding : UInt16
  deriving DecidableEq, Inhabited

structure Quote where
  network : Nat
  quoteId : Nat
  lease : Nat
  session : Nat
  client : AccountId
  operator : AccountId
  key : Nat
  asset : AssetDefId
  tariff : Tariff
  policy : Policy
  slot : UInt32
  starts : UInt64
  expires : UInt64
  grace : UInt64
  sigBytes : List UInt8
  deriving DecidableEq, Inhabited

structure Codec where
  parseIP : String → Option IP
  formatIP : IP → String
  assetLabel : AssetDefId → String
  xorId : AssetDefId
  leaseId : Nat → Nat → AccountId → Nat
  sessionId : Nat → Nat → AccountId → UInt32 → Nat
  custody : Nat → Nat → AssetDefId → AccountId
  validMlDsa : Nat → Bool
  edKey : Nat → Bool
  operatorKey : AccountId → Option Nat
  verifyQuoteSig : Quote → Bool
  encodedSize : Quote → Nat

def whitespace (c : Char) : Bool :=
  let n := c.toNat
  (9 ≤ n && n ≤ 13) || [32,133,160,5760,8232,8233,8239,8287,12288].contains n ||
    (8192 ≤ n && n ≤ 8202)

def bounded (str : String) (limit : Nat) : Bool :=
  !str.isEmpty && str.utf8ByteSize ≤ limit &&
  !str.toList.head?.any whitespace && !str.toList.getLast?.any whitespace &&
  !str.toList.any (fun c => c.toNat ≤ 31 || (127 ≤ c.toNat && c.toNat ≤ 159))

def dnsName (c : Codec) (s : String) : Bool :=
  !s.isEmpty && s.utf8ByteSize ≤ 253 && (c.parseIP s).isNone &&
    (s.splitOn ".").all fun l => !l.isEmpty && l.utf8ByteSize ≤ 63 &&
      !l.startsWith "-" && !l.endsWith "-" &&
      l.toList.all fun ch => ('a' ≤ ch && ch ≤ 'z') || ('0' ≤ ch && ch ≤ '9') || ch == '-'

def endpoint (c : Codec) (s : String) : Bool :=
  match s.splitOn "/" with
  | ["", proto, host, "udp", port, "quic"] =>
    let hostOK := if ["dns", "dns4", "dns6"].contains proto then dnsName c host else
      (c.parseIP host).any fun ip => c.formatIP ip == host && ip.isPublic &&
        (match ip with | .v4 _ => proto == "ip4" | .v6 _ => proto == "ip6")
    hostOK && port.toNat?.any fun n => 0 < n && n < 65536 && toString n == port
  | _ => false

def listBound (xs : List String) (lo hi bytes : Nat) : Bool :=
  lo ≤ xs.length && xs.length ≤ hi && xs.all (bounded · bytes) && decide xs.Nodup

def cidr (c : Codec) (s : String) : Option (IP × Nat) := do
  let [addr,p] := s.splitOn "/" | none
  let ip ← c.parseIP addr
  guard (c.formatIP ip == addr)
  let n ← p.toNat?
  guard (toString n == p && n ≤ ip.width && ip.raw % 2^(ip.width-n) == 0)
  return (ip,n)

def routes (c : Codec) (xs : List String) (minItems : Nat) : Option (List (IP × Nat)) := do
  guard (listBound xs minItems 64 128)
  let parsed ← xs.mapM (cidr c)
  guard (decide parsed.Nodup)
  return parsed

def dnsList (c : Codec) (xs : List String) : Bool :=
  listBound xs 1 8 64 && xs.all (fun a => (c.parseIP a).any fun ip => c.formatIP ip == a && ip.unicastDns) &&
  decide (xs.filterMap c.parseIP).Nodup

def clientTunnels (c : Codec) (slot : UInt32) : List String :=
  let offset := slot.toNat % 2^18 * 4 + 2
  [c.formatIP (.v4 (UInt32.ofNat (0x0ad00000 + offset))) ++ "/30",
   c.formatIP (.v6 (Fin.ofNat _ (0xfd537261657400000000000000000000 + offset))) ++ "/126"]

def policyOK (c : Codec) (q : Quote) : Bool := Id.run do
  let p := q.policy
  unless p.relay != 0 && c.validMlDsa p.mldsa && p.descriptor != 0 && p.spki != 0 &&
    p.certificate != 0 && p.directory != 0 && bounded p.endpoint 1024 && endpoint c p.endpoint &&
    bounded p.tlsName 253 && dnsName c p.tlsName && bounded p.meter 128 do return false
  let some ps := routes c p.pushes 1 | return false
  let some es := routes c p.excluded 0 | return false
  return dnsList c p.dns && !ps.any es.contains && p.flowBits == 24 && p.mtu == 1280 &&
    p.padding != 0 && q.slot.toNat < 2^18 && p.tunnels == clientTunnels c q.slot &&
    p.feeLabel == c.assetLabel q.asset && p.escrow == c.custody q.network q.lease q.asset &&
    q.starts ≤ q.expires && p.leaseSecs.toNat * 1000 < 2^64 &&
    q.expires.toNat - q.starts.toNat == p.leaseSecs.toNat * 1000 && p.leaseSecs != 0 &&
    q.expires ≤ p.trustUntil

def staticOK (c : Codec) (q : Quote) : Bool :=
  q.sigBytes.length == 64 && q.quoteId != 0 && q.lease != 0 && q.session != 0 &&
    q.lease == c.leaseId q.network q.quoteId q.client &&
    q.session == c.sessionId q.network q.quoteId q.client q.slot &&
    q.grace != 0 && q.expires.toNat + q.grace.toNat < 2^64 && q.asset == c.xorId &&
    q.tariff.fee != 0 && c.edKey q.key && policyOK c q && c.encodedSize q ≤ 32768

def verifyQuote (c : Codec) (q : Quote) : Bool :=
  (c.operatorKey q.operator).any c.edKey && c.verifyQuoteSig q

end Iroha.Isi.Custody.Vpn
