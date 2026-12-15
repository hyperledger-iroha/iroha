/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include <gflags/gflags.h>

#include <algorithm>
#include <charconv>
#include <filesystem>
#include <format>
#include <fstream>
#include <iostream>
#include <iterator>
#include <nlohmann/json.hpp>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "ametsuchi/impl/account_detail_json.hpp"
#include "ametsuchi/impl/pool_wrapper.hpp"
#include "ametsuchi/impl/rocksdb_common.hpp"
#include "common/result_try.hpp"
#include "logger/logger.hpp"
#include "logger/logger_manager.hpp"
#include "logger/logger_spdlog.hpp"
#include "main/impl/pg_connection_init.hpp"
#include "main/impl/rocksdb_connection_init.hpp"

using std::cout, std::cerr, std::endl;
using std::ostream;
using std::string_view;
using namespace std::string_view_literals;
using namespace iroha;
using namespace iroha::ametsuchi;
using namespace iroha::ametsuchi::fmtstrings;
using json = nlohmann::json;

///////////////////////////////////
// Todo c++20
// template <class T>
// concept Collection = requires(T&& t) {
//    t.begin();
//    t.end();
// };

template <typename NonContainer>
struct is_container : std::false_type {};
template <typename... Ts>
struct is_container<std::list<Ts...>> : std::true_type {};
template <typename... Ts>
struct is_container<std::vector<Ts...>> : std::true_type {};
template <typename... Ts>
struct is_container<std::set<Ts...>> : std::true_type {};

template <class C>
auto operator<<(std::ostream &os, C const &coll)
    -> std::enable_if_t<is_container<C>::value, std::ostream &> {
  os << "[";
  auto comma = "";
  for (auto const &element : coll) {
    os << comma << element;
    comma = ", ";
  }
  return os << "]";
}
///////////////////////////////////

namespace {
  std::string tolower(std::string_view src) {
    std::string dst;
    dst.reserve(src.size());
    for (auto const c : src) dst += (char)std::tolower(c);
    return dst;
  }
  std::string &tolower(std::string &srcdst) {
    for (auto &c : srcdst) c = (char)std::tolower(c);
    return srcdst;
  }
  std::string &&tolower(std::string &&srcdst) {
    tolower(srcdst);
    return std::move(srcdst);
  }
  template <typename CharT, size_t sz>
  constexpr auto tolower(CharT const (&str)[sz]) {
    std::array<CharT, sz> ret;
    const CharT *p = str;
    while (*p) ret[p - str] = std::tolower(*p++);
    return ret;
  }
}  // namespace

static bool ValidateNonEmpty(const char *flagname, std::string const &str) {
  return not str.empty();
}
// NOLINTNEXTLINE
DEFINE_string(pg_opt,
              "",
              // "dbname=iroha_default host=localhost port=5432 user=postgres "
              // "password=postgres",
              "Specify Postgres options line as in Irohad config file");
DEFINE_validator(pg_opt, &ValidateNonEmpty);
// NOLINTNEXTLINE
DEFINE_string(rocksdb_path, "", "Specify path to RocksDB");
DEFINE_validator(rocksdb_path, &ValidateNonEmpty);
DEFINE_bool(ignore_checking_with_schema_version, false, "Should schema version be checked");

logger::LoggerManagerTreePtr getDefaultLogManager() {
  return std::make_shared<logger::LoggerManagerTree>(logger::LoggerConfig{
      logger::LogLevel::kInfo, logger::getDefaultLogPatterns()});
}

// Check:
// Domains
// Accounts
// Accounts' assets
// Signatories
// Roles, permissions
//

std::shared_ptr<iroha::ametsuchi::PoolWrapper> pg_pool_wrapper_;
std::shared_ptr<iroha::ametsuchi::RocksDBContext> db_context_;

expected::Result<void> initialize() try {
  logger::LoggerManagerTreePtr log_manager = getDefaultLogManager();
  logger::LoggerPtr log = log_manager->getChild("")->getLogger();

  IROHA_EXPECTED_TRY_GET_VALUE(
      pool_wrapper,
      PgConnectionInit::init(
          StartupWsvDataPolicy::kReuse,
          PostgresOptions(
              FLAGS_pg_opt,
              "iroha_default",
              log_manager->getChild("PostgresOptions")->getLogger()),
          log_manager,
          true));
  pg_pool_wrapper_ = std::move(pool_wrapper);

  IROHA_EXPECTED_TRY_GET_VALUE(
      rdb_port,
      RdbConnectionInit::init(StartupWsvDataPolicy::kReuse,
                              RocksDbOptions{FLAGS_rocksdb_path},
                              log_manager));
  db_context_ =
      std::make_shared<ametsuchi::RocksDBContext>(std::move(rdb_port));

  return {};
} catch (std::exception const &ex) {
  return expected::makeError(ex.what());
}

#undef CHECK_EQUALS
#undef STR
#undef STRX
#define STRX(x) #x
#define STR(x) STRX(x)
#define PRINT_NAME_HAVE_DIFFERENT(name, x, y) \
  std::cout << std::format(name " have different " STR(x) ": '{}' and '{}'\n", (x), (y))
#define TYPES_PRINT_NAME_HAVE_DIFFERENT(type, name, x, y)               \
  std::cout << std::format(type "-s '{}' have different " STR(x) ": '{}' and '{}'\n", \
             (name),                                                    \
             (x),                                                       \
             (y))

#define CHECK_EQUALS(name, x, y)           \
  if ((x) != (y)) {                        \
    PRINT_NAME_HAVE_DIFFERENT(name, x, y); \
    checked_result = false;                \
  }
#define CHECK_EQUALS_RETURN(name, x, y)    \
  if ((x) != (y)) {                        \
    PRINT_NAME_HAVE_DIFFERENT(name, x, y); \
    return false;                          \
  }
#define CHECK_EQUALS_NAMED(type, name, x, y)               \
  if ((x) != (y)) {                                        \
    TYPES_PRINT_NAME_HAVE_DIFFERENT(type, (name), x, (y)); \
    checked_result = false;                                \
  }
#define CHECK_EQUALS_STR(type, name, x, y)               \
  if ((x) != (y)) {                                      \
    TYPES_PRINT_NAME_HAVE_DIFFERENT(                     \
        type, (name), short_string(x), short_string(y)); \
    checked_result = false;                              \
  }
#define CHECK_EQUALS_JSON(type, name, x, y)                \
  if ((x) != (y)) {                                        \
    auto xd = (x).dump();                                  \
    auto yd = (y).dump();                                  \
    TYPES_PRINT_NAME_HAVE_DIFFERENT(                       \
        type, (name), short_string(xd), short_string(yd)); \
    checked_result = false;                                \
  }
#define CHECK_EQUAL_RANGES(type, x, y)                        \
  if (not xequal((x), (y), [](auto const &l, auto const &r) { \
        return l.check_equals(r);                             \
      })) {                                                   \
    std::cout << std::format(type "-s have different " STR(x) ".\n");       \
    checked_result = false;                                   \
  }
#define COUNT_INEQUALITIES(type, name, x, y)                 \
  if ((x) != (y)) {                                          \
    ++inequalities_counter;                                  \
    TYPES_PRINT_NAME_HAVE_DIFFERENT(type, (name), (x), (y)); \
  }

template <class C1, class C2>
auto xequal(C1 &&c1, C2 &&c2) {
  using namespace std;
  return std::equal(begin(forward<C1>(c1)),
                    end(forward<C1>(c1)),
                    begin(forward<C2>(c2)),
                    end(forward<C2>(c2)));
}
template <class C1, class C2, class F>
auto xequal(C1 &&c1, C2 &&c2, F &&pred) {
  using namespace std;
  return std::equal(forward<C1>(c1).begin(),
                    forward<C1>(c1).end(),
                    forward<C2>(c2).begin(),
                    forward<C2>(c2).end(),
                    forward<F>(pred));
}

struct short_string {
  std::string_view sstr, dots;
  short_string(string_view sv) {
    sstr = sv.substr(0, 80);
    dots = sstr.size() < sv.size() ? "..." : "";
  }
  friend std::ostream &operator<<(std::ostream &os, short_string const &s) {
    return os << s.sstr << s.dots;
  }
};
template <>
struct std::formatter<short_string> {
  constexpr auto parse(std::format_parse_context &ctx) {
    return ctx.begin();
  }
  template <typename FormatContext>
  auto format(const short_string &s, FormatContext &ctx) const {
    return std::format_to(ctx.out(), "{}{}", s.sstr, s.dots);
  }
};

std::string_view get_unquoted_key(string_view &key) {
  using namespace fmtstrings;
  assert(key.size() and key.starts_with(kDelimiter));
  auto const delim_sz = kDelimiter.size();
  auto ret = key.substr(delim_sz, key.find(kDelimiter, delim_sz) - delim_sz);
  key = key.substr(ret.size() + delim_sz * 2);
  return ret;
}

template <typename _CharT, typename _Traits, typename _Alloc>
inline void unquote(std::basic_string<_CharT, _Traits, _Alloc> &data) {
  _CharT const *rptr = data.data();
  _CharT *wptr = (_CharT *)rptr;
  if (rptr[0] != _CharT('\0'))
    do {
      rptr += *rptr == _CharT('\\') ? 1ul : 0ul;
      *wptr++ = *rptr;
    } while (*rptr++ != _CharT('\0'));
  data.resize(data.size() - size_t(rptr - wptr));
}

struct Peer {
  std::string pubkey;
  std::string address;
  mutable std::string tls;

  bool operator<(Peer const &p) const {
    return pubkey < p.pubkey;
  }
  friend ostream &operator<<(ostream &os, Peer const &p) {
    return os << "\n  "
              << "pubkey:" << p.pubkey << " address:" << p.address
              << " tls:" << p.tls;
  }
  static Peer from_soci_row(soci::row const &row) {
    Peer p;
    row >> p.pubkey >> p.address;
    if (row.get_indicator(2) != soci::i_null)
      row >> p.tls;
    return p;
  }
  bool check_equals(Peer const &o) const {
    CHECK_EQUALS_RETURN("Peers", pubkey, o.pubkey)
    CHECK_EQUALS_RETURN("Peers", address, o.address)
    CHECK_EQUALS_RETURN("Peers", tls, o.tls)
    return true;
  }
};
struct Role {
  std::string name;
  std::string permissions;

  bool operator<(Role const &o) const {
    return name < o.name;
  }
  friend ostream &operator<<(ostream &os, Role const &r) {
    return os << "\n  "
              << "name:" << r.name << " permisions:" << r.permissions;
  }
  static Role from_soci_row(soci::row const &r) {
    Role o;
    r >> o.name >> o.permissions;
    return o;
  }
  static Role from_key_value(string_view &key, string_view val) {
    return Role{std::string{get_unquoted_key(key)}, std::string(val)};
  }
  bool check_equals(Role const &o) const {
    bool checked_result = true;
    CHECK_EQUALS_RETURN("Role-s", name, o.name)
    CHECK_EQUALS_NAMED("Role", name, permissions, o.permissions)
    return checked_result;
  }
};
struct AssetPrecision {
  std::string name;
  mutable long double precision;

  bool operator<(AssetPrecision const &o) const {
    return name < o.name;
  }
  friend ostream &operator<<(ostream &os, AssetPrecision const &a) {
    return os << a.name << ":" << a.precision;
  }
  bool check_equals(AssetPrecision const &o) const {
    CHECK_EQUALS_RETURN("AssetPrecision-s", name, o.name)
    CHECK_EQUALS_RETURN("AssetPrecision-s", precision, o.precision)
    return true;
  }
};
struct AssetQuantity {
  std::string name;
  mutable double quantity;  // maybe long double

  bool operator<(AssetQuantity const &o) const {
    return name < o.name;
  }
  friend ostream &operator<<(ostream &os, AssetQuantity const &a) {
    return os << a.name << ":" << a.quantity;
  }
  static AssetQuantity from_key_value(string_view &key, string_view val) {
    auto name = get_unquoted_key(key);
    assert(key.empty());
    return AssetQuantity{std::string(name),
                         std::stod(std::string(val))};  // maybe stold
  }
  bool check_equals(AssetQuantity const &o) const {
    CHECK_EQUALS_RETURN("AssetQuantity-s", name, o.name)
    bool checked_result = true;
    CHECK_EQUALS_NAMED("AssetQuantity", name, quantity, o.quantity);
    return checked_result;
  }
};
struct GrantablePermissions {
  std::string permittee_account_id;
  std::string permission_bits;
  bool operator<(GrantablePermissions const &o) const {
    if (permittee_account_id == o.permittee_account_id)
      return permission_bits < o.permission_bits;
    return permittee_account_id < o.permittee_account_id;
  }
  bool operator==(GrantablePermissions const &o) const {
    return permittee_account_id == o.permittee_account_id
        and permission_bits == o.permission_bits;
  }
  bool operator!=(GrantablePermissions const &o) const {
    return permittee_account_id != o.permittee_account_id
        and permission_bits != o.permission_bits;
  }
  int count_inequalities(GrantablePermissions const &o) const {
    int inequalities_counter = 0;
    COUNT_INEQUALITIES("GrantablePermissions",
                       "",
                       permittee_account_id,
                       o.permittee_account_id)
    COUNT_INEQUALITIES(
        "GrantablePermissions", "", permission_bits, o.permission_bits)
    return inequalities_counter;
  }
  friend std::ostream &operator<<(std::ostream &os,
                                  const GrantablePermissions &gp) {
    return os << "{" << gp.permittee_account_id << ":" << gp.permission_bits
              << "}";
  }
};
template <>
struct std::formatter<GrantablePermissions> {
  constexpr auto parse(std::format_parse_context &ctx) {
    return ctx.begin();
  }
  template <typename FormatContext>
  auto format(const GrantablePermissions &gp, FormatContext &ctx) const {
    return std::format_to(
        ctx.out(), "{{{}:{}}}", gp.permittee_account_id, gp.permission_bits);
  }
};

struct Account {
  std::string name;
  mutable nlohmann::json details_json = nlohmann::json::parse("{}");
  mutable long long quorum = 0;
  mutable std::set<AssetQuantity> assetsquantity;
  mutable std::set<std::string> roles;
  mutable std::set<std::string> signatories;
  mutable std::set<GrantablePermissions> grantable_permissions;

  bool operator<(Account const &o) const {
    return name < o.name;
  }
  friend ostream &operator<<(ostream &os, Account const &a) {
    auto jdump = a.details_json.dump();
    return os << "\n    " << a.name << ":"
              << "\n     details[" << jdump.size() << "]:'" << jdump << "'"
              << "\n     quorum:" << a.quorum << "\n     assets["
              << a.assetsquantity.size() << "]:[" << a.assetsquantity << "]"
              << "\n     roles[" << a.roles.size() << "]:[" << a.roles << "]"
              << "\n     grantable_permissions["
              << a.grantable_permissions.size() << "]:["
              << a.grantable_permissions << "]"
              << "\n     signatories[" << a.signatories.size() << "]:["
              << a.signatories << "]";
  }
  void from_key_value(string_view key, string_view /*val*/) {
    name = key.substr(0, key.find('/'));
    key = key.substr(name.size() + 1);
  }
  bool check_equals(Account const &o) const {
    bool checked_result = true;
    int inequalities_counter = 0;
    if (name != o.name) {
      std::cout << std::format("Accounts have different name: '{}' and '{}'\n", name, o.name);
      ++inequalities_counter;
      return false;
    }
    CHECK_EQUALS_JSON("Accounts", name, details_json, o.details_json)
    CHECK_EQUALS_NAMED("Accounts", name, quorum, o.quorum)
    if (assetsquantity.size() != o.assetsquantity.size()) {
      std::cout << std::format(
          "Accounts '{}' have different sizes of assetsquantity: '{}' and "
          "'{}'\n",
          name,
          assetsquantity.size(),
          o.assetsquantity.size());
      ++inequalities_counter;
      return false;
    }
    if (not xequal(
            assetsquantity, o.assetsquantity, [](auto const &l, auto const &r) {
              return l.check_equals(r);
            })) {
      std::cout << std::format("Accounts '{}' have different assetsquantity\n", name);
      ++inequalities_counter;
      return false;
    }
    if (not xequal(
            signatories, o.signatories, [&](auto const &l, auto const &r) {
              if (l != r) {
                std::cout << std::format(
                    "Accounts '{}' have different signatories '{}' and '{}'\n",
                    name,
                    l,
                    r);
                return false;
              }
              return true;
            })) {
      std::cout << std::format("Accounts '{}' have different signatories.\n", name);
      ++inequalities_counter;
    }
    if (not xequal(roles, o.roles, [&](auto const &l, auto const &r) {
          if (l != r) {
            std::cout << std::format("Accounts '{}' have different roles '{}' and '{}'\n",
                       name,
                       l,
                       r);
            return false;
          }
          return true;
        })) {
      std::cout << std::format("Accounts '{}' have different roles.\n", name);
      ++inequalities_counter;
    }
    if (not xequal(grantable_permissions,
                   o.grantable_permissions,
                   [&](auto const &l, auto const &r) {
                     if (l != r) {
                       std::cout << std::format(
                           "Accounts '{}' have different grantable_permissions "
                           "'{}' and '{}'\n",
                           name,
                           l,
                           r);
                       return false;
                     }
                     return true;
                   })) {
      std::cout << std::format(
          "Accounts '{}' have different grantable_permissions: sizes are {} "
          "and {}\n",
          name,
          grantable_permissions.size(),
          o.grantable_permissions.size());
      ++inequalities_counter;
    }
    return checked_result;
  }
};
struct Domain {
  std::string name;
  mutable std::string default_role;
  mutable std::set<Account> accounts;
  mutable std::set<AssetPrecision> assets_precision;

  bool operator<(Domain const &o) const {
    return name < o.name;
  }
  friend ostream &operator<<(ostream &os, Domain const &d) {
    // clang-format off
      os << "\n  " << d.name << ":"
         << "\n   default_role:" << d.default_role
         << "\n   accounts[" << d.accounts.size() << "]: [" << d.accounts << "]"
         << "\n   assets_precision: [" << d.assets_precision << "]\n";
    // clang-format on
    return os;
  }
  static Domain from_soci_row(soci::row const &row) {
    Domain d;
    row >> d.name >> d.default_role;
    return d;
  }
  bool check_equals(Domain const &other) const {
    if (name != other.name) {
      cout << "Domain names differ: '" << name << "' vs '" << other.name << "'"
           << endl;
      return false;
    }
    if (default_role != other.default_role) {
      cout << "Domain default_role differ: '" << default_role << "' vs '"
           << other.default_role << "'" << endl;
      return false;
    }
    if (not std::equal(
            begin(accounts),
            end(accounts),
            begin(other.accounts),
            end(other.accounts),
            [](auto const &l, auto const &r) { return l.check_equals(r); })) {
      std::cout << std::format("Domains '{}' have different accounts.\n", name);
      return false;
    }
    if (not std::equal(
            begin(assets_precision),
            end(assets_precision),
            begin(other.assets_precision),
            end(other.assets_precision),
            [](auto const &l, auto const &r) { return l.check_equals(r); })) {
      std::cout << std::format("Domains '{}' have different assets_precision.\n", name);
      return false;
    }
    return true;
  }
};

struct Wsv {
  std::string schema_version;
  unsigned long long top_block_height = 0;
  std::string top_block_hash;
  unsigned long long total_transactions_count = 0;
  std::set<Peer> peers;
  std::set<Peer> sync_peers;
  std::set<Role> roles;
  std::set<Domain> domains;
  /// Canonical "engine|..." tuples for Burrow/CallEngine state
  /// (engine_calls, burrow_account_data, burrow_account_key_value,
  /// burrow_tx_logs, burrow_tx_logs_topics). Both backends serialize
  /// their state into the same tuple format so plain set equality
  /// proves the states are identical.
  std::set<std::string> engine_entries;

  // clang-format off
   friend ostream& operator<<(ostream& os, Wsv const& w){
      os << " schema_version:"<<w.schema_version<<"\n"
         << " top_block_height:"<<w.top_block_height<<"\n"
         << " top_block_hash:"<<w.top_block_hash<<"\n"
         << " total_transactions_count:"<<w.total_transactions_count<<"\n"
         << " peers["<<w.peers.size()<<"]:[ " << w.peers << " ]\n"
         << " sync_peers["<<w.sync_peers.size()<<"]:[ " << w.sync_peers << " ]\n"
         << " roles["<<w.roles.size()<<"]:[ " << w.roles << " ]\n"
         << " domains["<<w.domains.size()<<"]:[ " << w.domains << " ]\n"
         << " engine_entries["<<w.engine_entries.size()<<"]:[\n";
      for (auto const &e : w.engine_entries) os << "  " << e << "\n";
      os << " ]\n";
      return os;
   }
  // clang-format on

  [[nodiscard]] bool check_equals(Wsv const &other) const {
    bool checked_result = true;
    CHECK_EQUALS("Wsv-s", schema_version, other.schema_version);
    CHECK_EQUALS("Wsv-s", top_block_height, other.top_block_height);
    CHECK_EQUALS("Wsv-s", top_block_hash, other.top_block_hash);
    CHECK_EQUALS(
        "Wsv-s", total_transactions_count, other.total_transactions_count)
    CHECK_EQUAL_RANGES("Wsv", peers, other.peers)
    CHECK_EQUAL_RANGES("Wsv", sync_peers, other.sync_peers)
    CHECK_EQUAL_RANGES("Wsv", roles, other.roles)
    CHECK_EQUAL_RANGES("Wsv", domains, other.domains)
    if (engine_entries != other.engine_entries) {
      std::set<std::string> only_rocks, only_pg;
      std::set_difference(engine_entries.begin(), engine_entries.end(),
                          other.engine_entries.begin(),
                          other.engine_entries.end(),
                          std::inserter(only_rocks, only_rocks.begin()));
      std::set_difference(other.engine_entries.begin(),
                          other.engine_entries.end(),
                          engine_entries.begin(), engine_entries.end(),
                          std::inserter(only_pg, only_pg.begin()));
      std::cout << std::format(
          "Wsv-s have different engine (CallEngine/Burrow) state: "
          "{} entries only in rocksdb, {} only in postgres.\n",
          only_rocks.size(),
          only_pg.size());
      size_t shown = 0;
      for (auto const &e : only_rocks) {
        if (shown++ >= 10) break;
        std::cout << "  rocksdb-only: " << e << "\n";
      }
      shown = 0;
      for (auto const &e : only_pg) {
        if (shown++ >= 10) break;
        std::cout << "  postgres-only: " << e << "\n";
      }
      checked_result = false;
    }
    return checked_result;
  }

  Domain const &find_domain_by_name(std::string domain_id) {
    Domain dom_to_find;
    dom_to_find.name =
        std::move(domain_id);  // fixme do not copy, find by const&
    auto it_dom = domains.find(dom_to_find);
    assert(it_dom != end(domains));
    return *it_dom;
  }
  Account const &find_account_by_id(std::string account_id) {
    auto const &[acc_name, dom_id] = staticSplitId<2ull>(account_id, "@");
    assert(acc_name.size());
    assert(dom_id.size());
    auto &dom = find_domain_by_name(std::string(dom_id));
    Account acc_to_find;
    acc_to_find.name =
        std::move(account_id);  // fixme do not copy, find by const&
    auto it_acc = dom.accounts.find(acc_to_find);
    assert(it_acc != end(dom.accounts));
    return *it_acc;
  }

  bool from_rocksdb(RocksDbCommon &);
  bool from_postgres(soci::session &);
};

bool Wsv::from_rocksdb(RocksDbCommon &rdbc) {
  std::map<std::string, std::set<GrantablePermissions>>
      grant_perms_map;  // required because permittee domain could not exist at
                        // the moment of iteration
  std::map<const Account *, size_t> assets_counts, details_count;
  unsigned peers_count = 0;        // Just to assert integrity
  unsigned sync_peers_count = 0;   // Just to assert integrity
  /// CallEngine state collected during enumeration. Backend-local ids
  /// (call_id, log_idx, ix) are resolved to logical
  /// (tx_hash, cmd_index, ordinal) identities after the scan so that
  /// equivalent histories compare equal regardless of id allocation.
  struct EngineLogEntry {
    uint64_t log_idx;
    std::string address;
    std::string data;
  };
  struct EngineTopicEntry {
    size_t ix;
    std::string topic;
  };
  std::map<std::string, std::pair<std::string, std::string>>
      engine_calls;  // call_id -> (tx_hash, cmd_index)
  std::map<std::string, std::string> engine_deploys;
  std::map<std::string, std::string> engine_responses;
  std::map<std::string, std::vector<EngineLogEntry>> engine_call_logs;
  std::map<std::string, std::vector<EngineTopicEntry>> engine_call_topics;
  std::set<std::string> engine_simple_entries;
  /// number of Ee/<tx_hash>/<cmd_index>/ entries seen; compared against
  /// engine_calls.size() to detect duplicate backend-local call ids
  size_t engine_call_entries = 0;
  /// set when collected evidence cannot be resolved completely
  bool engine_incomplete = false;
  auto status = rdbc.enumerate(
      [&](auto const &it, size_t key_sz) {
        auto key =
            string_view(it->key().data() + key_sz, it->key().size() - key_sz);
        auto const val = string_view(it->value().data(), it->value().size());
        auto key_starts_with_and_drop = [&key](string_view sv) {
          if (sv.size() > key.size())
            return false;
          auto it_key = begin(key);
          auto it_sv = begin(sv);
          while (it_sv != end(sv) and *it_key == *it_sv) ++it_key, ++it_sv;
          if (it_sv == end(sv)) {
            key = key.substr(sv.size());
            return true;
          }
          return false;
        };
        auto const has_params = [&key] {
          return !key.empty() && key.front() == fmtstrings::kDelimiter.front();
        };
        // cout << "-- " << key << endl;
        if (key_starts_with_and_drop(RDB_F_VERSION)) {
          assert(key.empty());
          schema_version = std::string{val};
          if (!FLAGS_ignore_checking_with_schema_version) {
            // The WSV key layout implemented here matches Iroha 1.x.
            // Warn on anything else instead of asserting: this is a
            // diagnostic tool and a hard failure hides all information.
            if (schema_version.rfind("1#", 0) != 0) {
              std::cout << std::format(
                  "WARNING: wsv_diff supports RocksDB WSV layout of "
                  "Iroha 1.x, found schema version '{}'. "
                  "Results may be unreliable.\n",
                  schema_version);
            }
          }
        } else if (key_starts_with_and_drop(RDB_NETWORK)) {
          if (key_starts_with_and_drop(RDB_PEERS)) {
            if (key_starts_with_and_drop(RDB_ADDRESS)) {
              auto pubkey = get_unquoted_key(key);
              assert(key.empty());
              auto const peer_was_inserted [[maybe_unused]] =
                  peers.insert(Peer{std::string(pubkey), std::string(val), ""})
                      .second;
              assert(peer_was_inserted);
            } else if (key_starts_with_and_drop(RDB_TLS)) {
              auto pubkey = get_unquoted_key(key);
              assert(key.empty());
              auto it_peer = peers.find(Peer{std::string(pubkey), "", ""});
              assert(it_peer != end(peers));  // must exist
              it_peer->tls = std::string(val);
            } else if (key_starts_with_and_drop(RDB_F_PEERS_COUNT)) {
              assert(key.empty());
              peers_count = std::stoull(std::string(val));
            } else {
              assert(0 && "unexpected key under RDB_ROOT RDB_WSV RDB_PEERS");
            }
          }  // RDB_PEERS
          else if (key_starts_with_and_drop(RDB_S_PEERS)) {
            if (key_starts_with_and_drop(RDB_ADDRESS)) {
              auto pubkey = get_unquoted_key(key);
              assert(key.empty());
              auto const peer_was_inserted [[maybe_unused]] =
                  sync_peers.insert(
                      Peer{std::string(pubkey), std::string(val), ""})
                      .second;
              assert(peer_was_inserted);
            } else if (key_starts_with_and_drop(RDB_TLS)) {
              auto pubkey = get_unquoted_key(key);
              assert(key.empty());
              auto it_peer =
                  sync_peers.find(Peer{std::string(pubkey), "", ""});
              assert(it_peer != end(sync_peers));  // must exist
              it_peer->tls = std::string(val);
            } else if (key_starts_with_and_drop(RDB_F_PEERS_COUNT)) {
              assert(key.empty());
              sync_peers_count = std::stoull(std::string(val));
            } else {
              assert(0
                     && "unexpected key under RDB_ROOT RDB_WSV RDB_S_PEERS");
            }
          }  // RDB_S_PEERS
          else if (key_starts_with_and_drop(RDB_STORE)) {
            if (key_starts_with_and_drop(RDB_F_TOP_BLOCK)) {
              assert(key.empty());
              auto height_str = val.substr(0, val.find('#'));
              top_block_height = stoull(std::string(height_str));
              top_block_hash = std::string(val.substr(height_str.size() + 1));
            } else if (key_starts_with_and_drop(RDB_F_TOTAL_COUNT)) {
              assert(key.empty());
              assert(0 && "unexpected key nsV");
            } else {
              assert(0);
            }
          } else {
            cout << "Unexpected key '" << key << "'" << endl;
            assert(0);
          }
        }  // RDB_NETWORK
        else if (key_starts_with_and_drop(RDB_ROLES)) {
          auto const role_was_inserted [[maybe_unused]] =
              roles.emplace(Role::from_key_value(key, val)).second;
          assert(key.empty());
          assert(role_was_inserted && "Role was not inserted");
        } else if (key_starts_with_and_drop(RDB_DOMAIN)) {
          if (key_starts_with_and_drop(RDB_F_TOTAL_COUNT)) {
            unsigned long long domains_count [[maybe_unused]] =
                std::stoull(std::string(val));
            assert(domains.size() == domains_count);
          } else {  // if (key_starts_with_and_drop(fmtstrings::kDelimiter)) {
            auto domname = get_unquoted_key(key);
            auto [it_dom, inserted_dom] = domains.insert(
                Domain{std::string(domname), std::string(val), {}, {}});
            auto &dom = *it_dom;
            if (key.empty()) {
              assert(inserted_dom);
            } else {
              if (key_starts_with_and_drop(RDB_ACCOUNTS)) {
                auto accname = get_unquoted_key(key);
                Account acc_to_insert;
                acc_to_insert.name = (std::string(accname) += "@") += domname;
                auto [it_acc, inserted] = dom.accounts.insert(acc_to_insert);
                auto &acc = *it_acc;
                if (key_starts_with_and_drop(RDB_ASSETS)) {
                  auto const asset_was_inserted [[maybe_unused]] =
                      acc.assetsquantity
                          .emplace(AssetQuantity::from_key_value(key, val))
                          .second;
                  assert(key.empty());
                  assert(asset_was_inserted
                         && "AssetQuantity was not inserted");
                } else if (key_starts_with_and_drop(RDB_SIGNATORIES)) {
                  auto signame = get_unquoted_key(key);
                  assert(key.empty());
                  auto const inserted [[maybe_unused]] =
                      acc.signatories.emplace(tolower(signame)).second;
                  assert(inserted && "Signatory failed to insert");
                } else if (key_starts_with_and_drop(RDB_ROLES)) {
                  auto rolename = get_unquoted_key(key);
                  assert(key.empty());  // there must be no subkeys
                  auto flags = val;
                  (void)(flags);  // unused at the moment
                  auto const role_was_inserted [[maybe_unused]] =
                      acc.roles.insert(std::string(rolename)).second;
                  assert(role_was_inserted && "Role was not inserted");
                } else if (key_starts_with_and_drop(RDB_OPTIONS)) {
                  if (key_starts_with_and_drop(RDB_F_QUORUM)) {
                    acc.quorum = stoll(std::string(val));
                  } else if (key_starts_with_and_drop(RDB_F_ASSET_SIZE)) {
                    assets_counts[&acc] = stoull(std::string(val));
                  } else if (key_starts_with_and_drop(
                                 RDB_F_TOTAL_COUNT)) {  // kAccountDetailsCount
                    details_count[&acc] = stoull(std::string(val));
                  } else {
                    assert(0 && "unexpected");
                  }
                  assert(key.empty());
                } else if (key_starts_with_and_drop(RDB_DETAILS)) {
                  auto *jso = &acc.details_json;
                  do {
                    auto subkey = get_unquoted_key(key);
                    jso = &((*jso)[std::string(subkey)]);
                  } while (key.size());
                  std::string unquoted_val(val);
                  if (val.find('\0') == string_view::npos)
                    unquote(unquoted_val);
                  *jso = unquoted_val;
                  assert(key.empty());
                } else if (key_starts_with_and_drop(RDB_GRANTABLE_PER)) {
                  auto permittee_acc = get_unquoted_key(key);
                  assert(key.empty());
                  auto peracc_id = (std::string(
                      permittee_acc));  // += "@") += permittee_dom;
                  GrantablePermissions gp{peracc_id, std::string(val)};
                  grant_perms_map[acc.name].insert(gp);
                } else {
                  assert(0 && "unexpected key under wDa");
                }
              } else if (key_starts_with_and_drop(RDB_ASSETS)) {
                auto assname = get_unquoted_key(key);
                assert(key.empty());
                auto asset_id = ((std::string(assname) += "#") += domname);
                AssetPrecision ap{asset_id, std::stold(std::string(val))};
                auto const asset_precision_was_inserted [[maybe_unused]] =
                    dom.assets_precision.insert(ap).second;
                assert(asset_precision_was_inserted
                       && "AssetPrecision was not inserted");
              } else {
                assert(0 && "unexpected key under wD, acceptable wDa,wDx");
              }
            }
          }
        }  // RDB_DOMAIN
        else if (key_starts_with_and_drop(RDB_TRANSACTIONS)) {
          if (key_starts_with_and_drop(RDB_F_TOTAL_COUNT)) {
            total_transactions_count =
                std::stoull(std::string(val));  // fixme do not create string
          } else if (key_starts_with_and_drop(RDB_ACCOUNTS)) {
#if 0  /// This could be used for future database layout validaition
       /// and future deeper transactions index validation.
            auto accid = get_unquoted_key(key);
            auto& acc = find_account_by_id(std::string(accid));
            (void)acc;
            if (key_starts_with_and_drop(RDB_F_TOTAL_COUNT)) {
              // TODO select count(*) from tx_positions where
              // creator_id='did@identity' and asset_id is NULL
              key = {};
            } else if (key_starts_with_and_drop(RDB_POSITION)) {
              // This is to validate DB layout
              key = {};
            } else if (key_starts_with_and_drop(RDB_TIMESTAMP)) {
              // This is to validate DB layout
              key = {};
            } else {
              std::cout << std::format("Wrong RocksDB layout: unexpected key '{}'\n",
                         string_view(it->key().data() + key_sz,
                                     it->key().size() - key_sz));
              std::abort();
              assert(0 and "Wrong DB layout- unexpected key");
            }
#else
            key = {};
#endif
          } else if (key_starts_with_and_drop(RDB_STATUSES)) {
            // This is to validate DB layout
            key = {};
          } else {
            std::cout << std::format("Wrong RocksDB layout: unexpected key '{}'\n",
                       string_view(it->key().data() + key_sz,
                                   it->key().size() - key_sz));
            std::abort();
            assert(
                0
                and "Wrong DB layout - unexpected key under RDB_TRANSACTIONS");
          }
        }  // RDB_TRANSACTIONS
        else if (key_starts_with_and_drop(RDB_SETTINGS)) {
          // This is to validate DB layout
          key = {};
        } else if (key_starts_with_and_drop(RDB_EVM_STORAGE)) {
          // CallEngine/Burrow state. Layout (see rocksdb_common.hpp):
          //   Ee/<tx_hash>/<cmd_index>/ -> call_id        (e = engine calls)
          //   EeX                     -> next call id    (counter, skipped)
          //   Ea/<address>/           -> account data    (a = accounts)
          //   EA/<address>/<key>/     -> storage kv      (A = account kv)
          //   EW/<call_id>/           -> created address (W = deploys)
          //   ER/<call_id>/           -> "callee|response" (R = calls)
          //   Ey/<call_id>/<ix>/      -> "log_idx#addr#data" (y = logs)
          //   EyX                     -> next log ix     (counter, skipped)
          //   EY/<log_idx>/<ix>/      -> topic           (Y = topics)
          if (key_starts_with_and_drop(RDB_ENGINE_CALLS)) {
            if (has_params()) {
              auto const tx_hash = get_unquoted_key(key);
              auto const cmd_index = get_unquoted_key(key);
              ++engine_call_entries;
              engine_calls[std::string(val)] = {std::string(tx_hash),
                                                std::string(cmd_index)};
            }
            // else: next-call-id counter, nothing to compare
          } else if (key_starts_with_and_drop(RDB_ACCOUNT_KV)) {
            if (has_params()) {
              auto const addr = get_unquoted_key(key);
              auto const k = get_unquoted_key(key);
              engine_simple_entries.insert(
                  "kv|" + std::string(addr) + "|" + std::string(k) + "|"
                  + std::string(val));
            }
          } else if (key_starts_with_and_drop(RDB_ACCOUNTS)) {
            if (has_params()) {
              auto const addr = get_unquoted_key(key);
              engine_simple_entries.insert("acct|" + std::string(addr) + "|"
                                           + std::string(val));
            }
          } else if (key_starts_with_and_drop(RDB_EC_DEPLOYS)) {
            if (has_params()) {
              auto const call_id = get_unquoted_key(key);
              engine_deploys[std::string(call_id)] = std::string(val);
            }
          } else if (key_starts_with_and_drop(RDB_EC_CON_CALLS)) {
            if (has_params()) {
              auto const call_id = get_unquoted_key(key);
              engine_responses[std::string(call_id)] = std::string(val);
            }
          } else if (key_starts_with_and_drop(RDB_LOGS)) {
            if (has_params()) {
              auto const call_id = get_unquoted_key(key);
              // Legacy keys end in a timestamp. Only the ID in the value
              // records emission order on both old and new stores.
              auto const sep1 = val.find('#');
              auto const sep2 =
                  sep1 == string_view::npos ? sep1 : val.find('#', sep1 + 1);
              if (sep1 != string_view::npos && sep2 != string_view::npos) {
                uint64_t log_idx;
                const auto end = val.data() + sep1;
                const auto [ptr, ec] =
                    std::from_chars(val.data(), end, log_idx);
                if (ec != std::errc{} || ptr != end) {
                  std::cerr << "Invalid CallEngine log ID: " << val << '\n';
                  engine_incomplete = true;
                  return false;
                }
                engine_call_logs[std::string(call_id)].push_back(
                    {log_idx,
                     std::string(val.substr(sep1 + 1, sep2 - sep1 - 1)),
                     std::string(val.substr(sep2 + 1))});
              } else {
                std::cout << "Unexpected CallEngine log value '" << val
                          << "'" << std::endl;
                engine_incomplete = true;
              }
            }
            // else: next-log-ix counter, nothing to compare
          } else if (key_starts_with_and_drop(RDB_TOPICS)) {
            if (has_params()) {
              auto const log_idx = get_unquoted_key(key);
              auto const ix = get_unquoted_key(key);
              engine_call_topics[std::string(log_idx)].push_back(
                  {std::stoull(std::string(ix)), std::string(val)});
            }
          } else {
            std::cout << "Unexpected CallEngine key '" << key << "'" << std::endl;
            engine_incomplete = true;
          }
          key = {};
        } else {
          assert(0
                 && "unexpected key under RDB_ROOT RDB_WSV '" RDB_ROOT RDB_WSV
                    "'");
        }
        assert(key.empty());
        return true;
      },
      iroha::ametsuchi::RocksDBPort::ColumnFamilyType::kWsv,
      RDB_ROOT RDB_WSV);
  for (auto &[permaccid, gp_set] : grant_perms_map) {
    auto &acc = find_account_by_id(permaccid);
    acc.grantable_permissions = std::move(gp_set);
  }
  for ([[maybe_unused]] auto &acc_assnt : assets_counts) {
    assert(acc_assnt.first->assetsquantity.size() == acc_assnt.second);
  }
  for (auto &[acc, detcnt] : details_count) {
    size_t wrcnt = 0;
    for (auto &writer : acc->details_json) wrcnt += writer.size();
    if (wrcnt != detcnt) {
      cout << "acc->name" << acc->name << endl;
      cout << acc->details_json.dump(2) << endl;
      cout << "acc->details_json[writer].size():" << wrcnt
           << " detcnt:" << detcnt << endl;
    }
    assert(wrcnt == detcnt);
  }
  assert(peers_count == peers.size());
  assert(sync_peers_count == sync_peers.size());

  // Resolve backend-local ids to logical identities. Canonical tuple
  // formats (must match Wsv::from_postgres exactly):
  //   call|<tx_hash>|<cmd_index>|<callee>|<created_address>|
  //   <engine_response>
  //   log|<tx_hash>|<cmd_index>|<ordinal>|<address>|<data>
  //   topic|<tx_hash>|<cmd_index>|<log_ordinal>|<topic_ordinal>|<topic>
  // ordinals are positions within the owning call/log, preserving log
  // and topic order and multiplicity.
  std::map<std::string, std::string> call_logical;  // call_id -> tx|cmd
  for (auto const &[call_id, hash_and_index] : engine_calls) {
    call_logical[call_id] =
        hash_and_index.first + "|" + hash_and_index.second;
  }
  if (engine_call_entries != engine_calls.size()) {
    // two command identities share one backend-local call id: evidence
    // about at least one of them was lost
    engine_incomplete = true;
  }
  for (auto const &[call_id, _] : engine_deploys) {
    if (not call_logical.count(call_id))
      engine_incomplete = true;
  }
  for (auto const &[call_id, _] : engine_responses) {
    if (not call_logical.count(call_id))
      engine_incomplete = true;
  }
  std::map<std::string, std::string> log_logical;  // log_idx -> tx|cmd|ord

  for (auto &[call_id, hash_and_index] : engine_calls) {
    auto &[tx_hash, cmd_index] = hash_and_index;
    std::string callee, created_address, engine_response;
    if (auto it = engine_deploys.find(call_id);
        it != engine_deploys.end()) {
      created_address = it->second;
    }
    if (auto it = engine_responses.find(call_id);
        it != engine_responses.end()) {
      // value format: "<callee>|<response>" (response may be empty)
      auto const sep = it->second.find('|');
      callee = it->second.substr(0, sep);
      if (sep != std::string::npos)
        engine_response = it->second.substr(sep + 1);
    }
    engine_entries.insert("call|" + tx_hash + "|" + cmd_index + "|" + callee
                          + "|" + created_address + "|" + engine_response);
  }

  const auto by_ix = [](const auto &lhs, const auto &rhs) {
    return lhs.ix < rhs.ix;
  };
  for (auto &[call_id, logs] : engine_call_logs) {
    auto const call_it = call_logical.find(call_id);
    if (call_it == call_logical.end()) {
      // a log without its call means the snapshot is incomplete
      engine_incomplete = true;
      continue;
    }
    std::ranges::sort(logs, {}, &EngineLogEntry::log_idx);
    size_t ordinal = 0;
    for (auto const &[log_idx, address, data] : logs) {
      auto const prefix = call_it->second + "|" + std::to_string(ordinal++);
      if (!log_logical.emplace(std::to_string(log_idx), prefix).second)
        engine_incomplete = true;
      engine_entries.insert("log|" + prefix + "|" + address + "|" + data);
    }
  }
  for (auto &[log_idx, topics] : engine_call_topics) {
    auto const log_it = log_logical.find(log_idx);
    if (log_it == log_logical.end()) {
      engine_incomplete = true;
      continue;
    }
    std::sort(topics.begin(), topics.end(), by_ix);
    size_t ordinal = 0;
    for (auto const &[ix, topic] : topics) {
      if (ix != ordinal)
        engine_incomplete = true;
      engine_entries.insert("topic|" + log_it->second + "|"
                            + std::to_string(ordinal++) + "|" + topic);
    }
  }
  engine_entries.insert(engine_simple_entries.begin(),
                        engine_simple_entries.end());

  return status.ok() && !engine_incomplete;
}

bool Wsv::from_postgres(soci::session &sql) {
  using namespace soci;

  struct {
    std::string ma, mi, pa;
  } version;
  sql << "SELECT iroha_major,iroha_minor,iroha_patch FROM schema_version",
      into(version.ma), into(version.mi), into(version.pa);
  schema_version = ((((std::string{} += version.ma) += "#") += version.mi) +=
                    "#") += version.pa;

  sql << "select height,hash from top_block_info", into(top_block_height),
      into(top_block_hash);

  // Three different ways to obtain total number of transactions.
  sql << "select count(distinct hash) from tx_positions",
      into(total_transactions_count);
  unsigned long long counter;
  sql << "select count(*) from tx_positions where asset_id is null",
      into(counter);
  assert(total_transactions_count == counter);
  sql << "select count(*) from tx_status_by_hash where status = true",
      into(counter);
  assert(total_transactions_count == counter);

  rowset<row> rs = (sql.prepare << "SELECT * FROM peer");
  for (auto &r : rs) {
    auto const inserted [[maybe_unused]] =
        peers.insert(Peer::from_soci_row(r)).second;
    assert(inserted && "Peer was not inserted");
  }

  rs = (sql.prepare << "SELECT * FROM domain");
  for (auto &r : rs) {
    auto const inserted [[maybe_unused]] =
        domains.emplace(Domain::from_soci_row(r)).second;
    assert(inserted && "Domain was not inserted");
  }

  rs = (sql.prepare
        << "SELECT role_id, permission::text AS permission "
           "FROM role_has_permissions");
  for (auto &r : rs) {
    auto const inserted [[maybe_unused]] =
        roles.insert(Role::from_soci_row(r)).second;
    assert(inserted && "Role was not inserted");
  }

  rs = (sql.prepare << "SELECT * FROM asset");
  for (auto &r : rs) {
    std::string asset_id, dom_id;
    int32_t precision;
    r >> asset_id >> dom_id >> precision;
    Domain dom_to_find;
    dom_to_find.name = dom_id;
    auto it_dom = domains.find(dom_to_find);
    assert(it_dom != end(domains));
    auto &dom = *it_dom;
    auto const inserted [[maybe_unused]] =
        dom.assets_precision
            .insert(AssetPrecision{asset_id, (long double)precision})
            .second;
    assert(inserted && "AssetPrecision was not inserted");
  }

  rs = (sql.prepare << "SELECT * FROM account");
  for (auto &r : rs) {
    std::string account_id, dom_id, data;
    int32_t quorum;
    r >> account_id >> dom_id >> quorum >> data;
    auto &dom = find_domain_by_name(std::move(dom_id));
    Account acc_to_insert;
    acc_to_insert.name = std::move(account_id);
    acc_to_insert.quorum = std::move(quorum);
    acc_to_insert.details_json =
        json::parse(publicPostgresDetails(std::move(data)));
    auto const inserted [[maybe_unused]] =
        dom.accounts.insert(acc_to_insert).second;
    assert(inserted && "Account was not inserted");
  }

  rs = (sql.prepare << "SELECT * FROM account_has_asset");
  for (auto &r : rs) {
    std::string account_id, asset_id;
    double amount;
    r >> account_id >> asset_id >> amount;
    auto &acc = find_account_by_id(std::move(account_id));
    AssetQuantity aq_to_insert{std::move(asset_id), std::move(amount)};
    auto const inserted [[maybe_unused]] =
        acc.assetsquantity.insert(aq_to_insert).second;
    assert(inserted && "AssetQuantity was not inserted");
  }

  rs = (sql.prepare << "SELECT * FROM account_has_signatory");
  for (auto &r : rs) {
    std::string account_id, public_key;
    r >> account_id >> public_key;
    auto &acc = find_account_by_id(std::move(account_id));
    auto const inserted [[maybe_unused]] =
        acc.signatories.insert(tolower(std::move(public_key))).second;
    assert(inserted
           && "public_key was not inserted to domains.accounts.signatories");
  }

  rs = (sql.prepare << "SELECT * FROM account_has_roles");
  for (auto &r : rs) {
    std::string account_id, role_id;
    r >> account_id >> role_id;
    auto &acc = find_account_by_id(std::move(account_id));
    auto const inserted [[maybe_unused]] =
        acc.roles.insert(std::move(role_id)).second;
    assert(inserted
           && "Role was not inserted to domains[id].accounts[id].roles");
  }

  rs = (sql.prepare
        << "SELECT permittee_account_id, account_id, "
           "permission::text AS permission "
           "FROM account_has_grantable_permissions");
  for (auto &r : rs) {
    std::string permitter_account_id;
    GrantablePermissions gp;
    r >> permitter_account_id >> gp.permittee_account_id >> gp.permission_bits;
    auto &acc = find_account_by_id(permitter_account_id);
    auto [it_gp, inserted] = acc.grantable_permissions.insert(gp);
    if (!inserted) {
      std::cout << std::format("--gp {} already exist in acc {}: {}\n",
                 gp,
                 permitter_account_id,
                 *it_gp);
      cout << "acc.grantable_permissions:[" << acc.grantable_permissions << "]"
           << endl;
    }
    assert(inserted && "grantable_permissions failed to insert");
  }

  rs = (sql.prepare << "SELECT * FROM sync_peer");
  for (auto &r : rs) {
    auto const inserted [[maybe_unused]] =
        sync_peers.insert(Peer::from_soci_row(r)).second;
    assert(inserted && "Sync peer was not inserted");
  }

  // CallEngine/Burrow state. Tuple formats must match
  // Wsv::from_rocksdb exactly. Older schemas may not have the engine
  // tables at all; in that case the engine state is legitimately
  // absent. Any other read failure means the snapshot is incomplete
  // and must fail the comparison instead of silently comparing an
  // empty engine state.
  int engine_tables = 0;
  sql << "SELECT count(*) FROM pg_catalog.pg_tables "
         "WHERE schemaname = current_schema() AND tablename IN "
         "('engine_calls','burrow_tx_logs','burrow_tx_logs_topics',"
         "'burrow_account_data','burrow_account_key_value')",
      into(engine_tables);
  if (engine_tables == 0 && version.ma == "1"
      && (version.mi == "0" || version.mi == "1")) {
    return true;
  }
  if (engine_tables != 5) {
    std::cerr << "Incomplete PostgreSQL Burrow schema: found " << engine_tables
              << " of 5 tables\n";
    return false;
  }

  try {
    std::map<int, std::string> call_logical;     // call_id -> tx|cmd
    std::map<long long, std::string> log_logical;  // log_idx -> tx|cmd|ord

    rs = (sql.prepare
          << "SELECT call_id, tx_hash, cmd_index, coalesce(callee, ''), "
             "coalesce(created_address, ''), coalesce(engine_response, '') "
             "FROM engine_calls");
    for (auto &r : rs) {
      int call_id;
      std::string tx_hash, callee, created_address, engine_response;
      long long cmd_index;
      r >> call_id >> tx_hash >> cmd_index >> callee >> created_address
        >> engine_response;
      auto const cmd_str = std::to_string(cmd_index);
      call_logical[call_id] = tx_hash + "|" + cmd_str;
      engine_entries.insert("call|" + tx_hash + "|" + cmd_str + "|" + callee
                            + "|" + created_address + "|" + engine_response);
    }

    // logs grouped per call; log_idx order is emission order
    struct PgLog {
      long long log_idx;
      std::string address;
      std::string data;
    };
    std::map<int, std::vector<PgLog>> logs_by_call;
    rs = (sql.prepare
          << "SELECT call_id, log_idx, lower(address), data FROM burrow_tx_logs "
             "ORDER BY log_idx");
    for (auto &r : rs) {
      int call_id;
      PgLog log;
      r >> call_id >> log.log_idx >> log.address >> log.data;
      logs_by_call[call_id].push_back(std::move(log));
    }
    for (auto &[call_id, logs] : logs_by_call) {
      auto const call_it = call_logical.find(call_id);
      if (call_it == call_logical.end()) {
        std::cout << "CallEngine log references unknown call_id " << call_id
                  << std::endl;
        return false;
      }
      size_t ordinal = 0;
      for (auto const &log : logs) {
        auto const prefix = call_it->second + "|" + std::to_string(ordinal++);
        log_logical[log.log_idx] = prefix;
        engine_entries.insert("log|" + prefix + "|" + log.address + "|"
                              + log.data);
      }
    }

    int has_positions = 0;
    sql << "SELECT count(*) FROM information_schema.columns "
           "WHERE table_name='burrow_tx_logs_topics' AND table_schema=current_schema() "
           "AND column_name='topic_index'", into(has_positions);
    // On a legacy snapshot at most one topic per log has provable order.
    const std::string topic_query =
        std::string("SELECT log_idx, topic, ") + (has_positions ? "topic_index" : "0")
        + " FROM burrow_tx_logs_topics ORDER BY 1, 3";
    rs = (sql.prepare << topic_query);
    std::map<long long, std::vector<std::string>> topics_by_log;
    for (auto &r : rs) {
      long long log_idx;
      std::string topic;
      int position;
      r >> log_idx >> topic >> position;
      auto &topics = topics_by_log[log_idx];
      if (position < 0 || static_cast<size_t>(position) != topics.size()) {
        std::cerr << "Missing or ambiguous Burrow topic position for log " << log_idx << '\n';
        return false;
      }
      topics.push_back(std::move(topic));
    }
    for (auto &[log_idx, topics] : topics_by_log) {
      auto const log_it = log_logical.find(log_idx);
      if (log_it == log_logical.end()) {
        std::cout << "CallEngine topic references unknown log_idx " << log_idx
                  << std::endl;
        return false;
      }
      for (size_t i = 0; i < topics.size(); ++i) {
        engine_entries.insert("topic|" + log_it->second + "|"
                              + std::to_string(i) + "|" + topics[i]);
      }
    }

    rs = (sql.prepare << "SELECT address, data FROM burrow_account_data");
    for (auto &r : rs) {
      std::string address, data;
      r >> address >> data;
      engine_entries.insert("acct|" + address + "|" + data);
    }

    rs = (sql.prepare
          << "SELECT address, key, value FROM burrow_account_key_value");
    for (auto &r : rs) {
      std::string address, key, value;
      r >> address >> key >> value;
      engine_entries.insert("kv|" + address + "|" + key + "|" + value);
    }
  } catch (std::exception const &e) {
    std::cout << "ERROR: could not read CallEngine/Burrow tables from "
                 "postgres ("
              << e.what()
              << "). The postgres snapshot is incomplete; the comparison "
                 "cannot be trusted."
              << std::endl;
    return false;
  }

  return true;
}

int wsv_check() try {
  using namespace std::chrono;

  cout << "Reading rocksdb... ";
  auto start_rd = std::chrono::system_clock::now();
  RocksDbCommon rdbc(db_context_);
  Wsv wsv_rocks;
  if (not wsv_rocks.from_rocksdb(rdbc)) {
    cerr << "ERROR: rocksdb WSV read incomplete; comparison aborted"
         << endl;
    return 1;
  }
  cout << "in "
       << duration_cast<milliseconds>(system_clock::now() - start_rd).count()
       << "ms" << endl;
  std::ofstream(std::filesystem::current_path() / "rockdb.wsv")
      << "wsv_rocks:\n"
      << wsv_rocks << endl;
  // cout << "-----------------------" << endl;
  cout << "Reading postgres... ";
  auto start_pg = std::chrono::system_clock::now();
  soci::session sql(*pg_pool_wrapper_->connection_pool_);
  Wsv wsv_postgres;
  if (not wsv_postgres.from_postgres(sql)) {
    cerr << "ERROR: postgres WSV read incomplete; comparison aborted"
         << endl;
    return 1;
  }
  cout << "in "
       << duration_cast<milliseconds>(system_clock::now() - start_pg).count()
       << "ms" << endl;
  std::ofstream(std::filesystem::current_path() / "postgres.wsv")
      << "wsv_postgres:\n"
      << wsv_postgres << endl;

  cout << "See detailed dumps in files rockdb.wsv and postgres.wsv" << endl;
  cout << "== VALIDATING ==" << endl;
  cout << "left is rocksdb, right is postgres" << endl;

  if (wsv_rocks.check_equals(wsv_postgres)) {
    // clang-format off
    cout << "░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░▒▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░▒▒▒▓▓██████████▓▓▒░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░▒▓██████████████████▓▒░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░▒███████████▓▓▓███▓▓▓▓█▓░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░▓███████████████▓▓▓▓█████▒░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░▒████████▓▓▓▓▒▒▒▒▒▒▒▒▒▒▒▓█▓░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░░░▒░░░░░░░░░░░░░░░░░░░░░░░░░▒█████████▓▓▓▒▒▒▒▒▒▒░▒▒▒▒▓▓░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░░▓▒▒░░░░▓▒▒▒░░░░░░░░░░░░░░░▒▓█████████▓████▓▒▒▒▓▓▓▓▓▒▓▒░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░░░▒▓▒▒░░░▒▒▒▒▒░░░░░░░░░░░░░░░▓████████▓█▓▓▒▓██▒▒▒▓▓▓▓▓▒▓▒░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░▒▒▒▒▒▒░░▒▒▒▒▒▒░░░░░░░░░░░░░░░▓███████▓▓▒▒▒▒▓██▒▒▒▒▒▒▒▒▒▓░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░░▓▒▒▒▒▒░░▒▒▒▒▒▒░░░░░░░░░░░░░░░░▓███████▓▓▒▒████▒▒▒▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░▒▓▒▒▒▒▒░▓▒▒▒▒▒▒░░░░░░░░░░░░░░░░▒████████▓▓██████▓▓▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░▒▒▒▒▒▒▒▓▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░████████████▓▓▓▓▒▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░▓▒▒▒▒▒▒▒▒▒▒▓▒▒▒░░░░░░░░░░░░░░░░░░▒███████▓▓▓▓▓▓▒▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░░▓▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░░░░██████▓▓██▓▓▓▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░▒▓▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░░░░▓█████▓▓▓▓▓▓▓▓▒▒▒▒▒░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░▒▒▒▒░░░░░░░░░░░░▓██████▓▓▓▒▒▒▒▒▒▒▒░░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░▒▓▓▒▒░░░░░░░░░░░░░▓███████▓▓▓▓▒▒▒▒▒░░░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░░░░░░░░░▒████████████▓▓▒▒▒░░░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░░░░░░░░▒▒███████████▓▓▒▒▒▒▒▒▓░░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░█▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░░░░░░▒▒▒▒▓▓█████████▓▓▓▓▓▓▓▓██▓░░░░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░░█▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░░▒▓█████████▓██████████████████▓▓▒▒▒░░░░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░▒██▓▓▓▓▓▓▓▓▓▒▒▒░░░░▒▒▒▒▓▓▒▒▒▒▓▓▓▓▓▓▓▓█▓█████████████▓▒▒▒▒▒▒▒▒▒░░░░░░░░░░░░░░░\n"
            "░░░░░░░░░░░░░▓▓▓▓▓▓▓▓▓▓▓▒░░░░▒▒▓▒▒▒░▒▒▓▓▓▓▓▓▓▓▓▒▒▒▒▓▓▓▓▓▓▓▓▓▓▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░░░░░░\n"
            "░░░░░░░░░░░▒█▓▓▓▓▓▓▒▒▒▓░░░▒▒▒▒▒▒▒▒▓▒▒▒▒▒▒▒▒▒▒▓▓▓▓▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░░░\n"
            "░░░░░░░░░░▒████▓▓▓▒▒▒▓▒░▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▓▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░░\n"
            "░░░░░░░░░▒██████▓▓▓▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░░\n"
            "░░░░░░░░▒██████▓▓▓▓▓▓▓▒▒▒▒▒▒▒▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░\n"
            "░░░░░░░░██████▓▓▓▓▓▓▓▓▓▓▓▓▓▒▒▒▒▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░\n"
            "░░░░░░░██████▓▓▓▒▓▓▒▒▓▓▒▒▒▓█▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░░\n"
            "░░░░░▒█████▓▓▓▓▓▓▓▓█▓▓▒▒▒▒▒▒▓█▓▒▒▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒░\n";
    // clang-format on
    cout << "~~~ WSV-s are same. Enjoy Iroha with RocksDB ~~~" << endl;
    return 0;
  } else {
    cout << "~~~ WSV-s DIFFER!!! ~~~" << endl;
    cout << "For future investigation use difftool on files rocksdb.wsv and "
            "postgres.wsv. Just like:"
         << endl;
    cout << "   diff <(tail -n+2 postgres.wsv) <(tail -n+2 rockdb.wsv)" << endl;
    cout << "(Here command tail is to drop first line.)" << endl;
    return 1;
  }

} catch (std::exception const &ex) {
  cerr << "Caught exception: " << ex.what() << endl;
  return 1;
}

int main(int argc, char *argv[]) {
  gflags::SetVersionString("0.1");
  gflags::ParseCommandLineFlags(&argc, &argv, true);

  if (auto result = initialize(); expected::hasError(result)) {
    cerr << "ERROR initialize: " << result.assumeError() << endl;
    return 1;
  }

  int status = wsv_check();

  // Required becouse RocksdbContext throws when destructed implicitly in exit()
  db_context_.reset();
  pg_pool_wrapper_.reset();

  return status;
}
