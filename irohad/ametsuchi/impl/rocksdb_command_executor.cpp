/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#include "ametsuchi/impl/rocksdb_command_executor.hpp"
#include "common/visitor.hpp"

#include <rocksdb/utilities/transaction.h>
#include <boost/algorithm/string.hpp>
#include <variant>
#include "ametsuchi/impl/executor_common.hpp"
#include "ametsuchi/impl/rocksdb_burrow_storage.hpp"
#include "ametsuchi/impl/rocksdb_specific_query_executor.hpp"
#include "ametsuchi/setting_query.hpp"
#include "ametsuchi/vm_caller.hpp"
#include "common/to_lower.hpp"
#include "interfaces/command_error_codes.hpp"
#include "interfaces/commands/add_asset_quantity.hpp"
#include "interfaces/commands/add_peer.hpp"
#include "interfaces/commands/add_signatory.hpp"
#include "interfaces/commands/append_role.hpp"
#include "interfaces/commands/call_engine.hpp"
#include "interfaces/commands/command.hpp"
#include "interfaces/commands/compare_and_set_account_detail.hpp"
#include "interfaces/commands/create_account.hpp"
#include "interfaces/commands/create_asset.hpp"
#include "interfaces/commands/create_domain.hpp"
#include "interfaces/commands/create_role.hpp"
#include "interfaces/commands/detach_role.hpp"
#include "interfaces/commands/grant_permission.hpp"
#include "interfaces/commands/remove_peer.hpp"
#include "interfaces/commands/remove_signatory.hpp"
#include "interfaces/commands/revoke_permission.hpp"
#include "interfaces/commands/set_account_detail.hpp"
#include "interfaces/commands/set_quorum.hpp"
#include "interfaces/commands/set_setting_value.hpp"
#include "interfaces/commands/subtract_asset_quantity.hpp"
#include "interfaces/commands/transfer_asset.hpp"
#include "interfaces/common_objects/string_view_types.hpp"
#include "main/rdb_status.hpp"
#include "main/subscription.hpp"
#include "common/std_format.hpp"

using namespace iroha;
using namespace iroha::ametsuchi;

using shared_model::interface::permissions::Grantable;
using shared_model::interface::permissions::Role;

using shared_model::interface::GrantablePermissionSet;
using shared_model::interface::RolePermissionSet;

RocksDbCommandExecutor::RocksDbCommandExecutor(
    std::shared_ptr<RocksDBContext> db_context,
    std::shared_ptr<shared_model::interface::PermissionToString> perm_converter,
    std::shared_ptr<RocksDbSpecificQueryExecutor> specific_query_executor,
    std::optional<std::reference_wrapper<const VmCaller>> vm_caller)
    : db_context_(std::move(db_context)),
      perm_converter_{std::move(perm_converter)},
      specific_query_executor_{std::move(specific_query_executor)},
      vm_caller_{vm_caller},
      db_transaction_(db_context_) {
  assert(db_context_);

  getSubscription()->dispatcher()->repeat(
      SubscriptionEngineHandlers::kMetrics,
      std::chrono::seconds(5ull),  /// repeat task execution period
      [wdb_context_(utils::make_weak(db_context_))]() {
        if (auto db_context = wdb_context_.lock()) {
          RocksDbCommon common(db_context);
          getSubscription()->notify(
              EventTypes::kOnRdbStats,
              RocksDbStatus{common.propGetBlockCacheCapacity(),
                            common.propGetBlockCacheUsage(),
                            common.propGetCurSzAllMemTables(),
                            common.propGetNumSnapshots(),
                            common.propGetTotalSSTFilesSize()});
        }
      },
      []() { return true; });
}

RocksDbCommandExecutor::~RocksDbCommandExecutor() = default;

void RocksDbCommandExecutor::setReceiptStaging(
    std::weak_ptr<const BlockStorage> staging) {
  if (vm_caller_)
    specific_query_executor_->setReceiptStaging(std::move(staging));
}

void RocksDbCommandExecutor::skipChanges() {
  RocksDbCommon common(db_context_);
  common.skip();
}

DatabaseTransaction &RocksDbCommandExecutor::dbSession() {
  return db_transaction_;
}

std::shared_ptr<RocksDBContext> RocksDbCommandExecutor::getSession() {
  return db_context_;
}

namespace {
/**
 * Bare command name ("CreateDomain", ...) - the same names the
 * PostgreSQL executor reports and the SDK error decoder keys on.
 * command.toString() renders a full field dump and must not be used
 * as the command name in error reports.
 */
template <typename CommandType>
std::string_view commandTypeName(const CommandType &) {
  using T = std::decay_t<CommandType>;
  namespace scm = shared_model::interface;
  if constexpr (std::is_same_v<T, scm::AddAssetQuantity>)
    return "AddAssetQuantity";
  else if constexpr (std::is_same_v<T, scm::AddPeer>)
    return "AddPeer";
  else if constexpr (std::is_same_v<T, scm::AddSignatory>)
    return "AddSignatory";
  else if constexpr (std::is_same_v<T, scm::AppendRole>)
    return "AppendRole";
  else if constexpr (std::is_same_v<T, scm::CallEngine>)
    return "CallEngine";
  else if constexpr (std::is_same_v<T, scm::CompareAndSetAccountDetail>)
    return "CompareAndSetAccountDetail";
  else if constexpr (std::is_same_v<T, scm::CreateAccount>)
    return "CreateAccount";
  else if constexpr (std::is_same_v<T, scm::CreateAsset>)
    return "CreateAsset";
  else if constexpr (std::is_same_v<T, scm::CreateDomain>)
    return "CreateDomain";
  else if constexpr (std::is_same_v<T, scm::CreateRole>)
    return "CreateRole";
  else if constexpr (std::is_same_v<T, scm::DetachRole>)
    return "DetachRole";
  else if constexpr (std::is_same_v<T, scm::GrantPermission>)
    return "GrantPermission";
  else if constexpr (std::is_same_v<T, scm::RemovePeer>)
    return "RemovePeer";
  else if constexpr (std::is_same_v<T, scm::RemoveSignatory>)
    return "RemoveSignatory";
  else if constexpr (std::is_same_v<T, scm::RevokePermission>)
    return "RevokePermission";
  else if constexpr (std::is_same_v<T, scm::SetAccountDetail>)
    return "SetAccountDetail";
  else if constexpr (std::is_same_v<T, scm::SetQuorum>)
    return "SetQuorum";
  else if constexpr (std::is_same_v<T, scm::SetSettingValue>)
    return "SetSettingValue";
  else if constexpr (std::is_same_v<T, scm::SubtractAssetQuantity>)
    return "SubtractAssetQuantity";
  else if constexpr (std::is_same_v<T, scm::TransferAsset>)
    return "TransferAsset";
  else
    static_assert(!sizeof(T*), "unhandled command type");
}
}  // namespace

CommandResult RocksDbCommandExecutor::execute(
    const shared_model::interface::Command &cmd,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType cmd_index,
    bool do_validation) {
  return iroha::visit(
      [this, &creator_account_id, &tx_hash, cmd_index, do_validation](
          const auto &command) -> CommandResult {
        const std::string_view cmd_name = commandTypeName(command);
        // TODO(iceseer): remove try-catch when commands will be implemented
        try {
          RolePermissionSet creator_permissions;
          RocksDbCommon common(db_context_);
          if (do_validation) {
            auto const &[account_name, domain_id] =
                staticSplitId<2ull>(creator_account_id);

            // get account permissions
            if (auto result =
                    accountPermissions(common, account_name, domain_id);
                expected::hasError(result))
              return expected::makeError(
                  CommandError{cmd_name,
                               result.assumeError().code,
                               result.assumeError().description});
            else
              creator_permissions = result.assumeValue();
          }

          if (auto result = (*this)(common,
                                    command,
                                    creator_account_id,
                                    tx_hash,
                                    cmd_index,
                                    do_validation,
                                    creator_permissions);
              expected::hasError(result))
            return expected::makeError(
                CommandError{cmd_name,
                             result.assumeError().code,
                             std::format("Command: {}. {}",
                                         command.toString(),
                                         result.assumeError().description)});

          return {};
        } catch (std::exception &e) {
          return expected::makeError(CommandError{
              cmd_name, command_error::kInternalError, e.what()});
        }
      },
      cmd.get());
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::AddAssetQuantity &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);
  auto const &[asset_name, domain_id] = staticSplitId<2>(command.assetId());
  auto const &amount = command.amount();

  if (do_validation)
    RDB_ERROR_CHECK(checkPermissions(domain_id,
                                     creator_domain_id,
                                     creator_permissions,
                                     Role::kAddAssetQty,
                                     Role::kAddDomainAssetQty));

  // check if asset exists and construct amount by precision
  RDB_TRY_GET_VALUE(asset_amount,
                    forAsset<kDbOperation::kGet, kDbEntry::kMustExist>(
                        common, asset_name, domain_id));
  shared_model::interface::Amount result(*asset_amount);

  RDB_TRY_GET_VALUE(
      account_asset_sz,
      forAccountAssetSize<kDbOperation::kGet, kDbEntry::kCanExist>(
          common, creator_account_name, creator_domain_id));
  uint64_t account_asset_size(account_asset_sz ? *account_asset_sz : 0ull);

  {  // get account asset balance
    RDB_TRY_GET_VALUE(balance,
                      forAccountAsset<kDbOperation::kGet, kDbEntry::kCanExist>(
                          common,
                          creator_account_name,
                          creator_domain_id,
                          command.assetId()));
    if (!balance)
      ++account_asset_size;
    else
      result = std::move(*balance);
  }

  result += amount;
  common.valueBuffer().assign(result.toStringRepr());
  if (common.valueBuffer()[0] == 'N')
    return makeError<void>(command_error::add_asset_quantity::kQuantityOverflow,
                           "Invalid asset {} amount {}",
                           command.assetId(),
                           result.toString());

  RDB_ERROR_CHECK(forAccountAsset<kDbOperation::kPut>(
      common, creator_account_name, creator_domain_id, command.assetId()));

  common.encode(account_asset_size);
  RDB_ERROR_CHECK(forAccountAssetSize<kDbOperation::kPut>(
      common, creator_account_name, creator_domain_id));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::AddPeer &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &peer = command.peer();
  if (do_validation)
    RDB_ERROR_CHECK(checkPermissions(creator_permissions, {Role::kAddPeer}));

  std::string pk;
  toLowerAppend(peer.pubkey(), pk);

  RDB_ERROR_CHECK(forPeerAddress<kDbOperation::kCheck, kDbEntry::kMustNotExist>(
      common, pk, false));
  RDB_ERROR_CHECK(forPeerAddress<kDbOperation::kCheck, kDbEntry::kMustNotExist>(
      common, pk, true));

  RDB_TRY_GET_VALUE(opt_peers_count,
                    forPeersCount<kDbOperation::kGet, kDbEntry::kCanExist>(
                        common, peer.isSyncingPeer()));

  common.encode((opt_peers_count ? *opt_peers_count : 0ull) + 1ull);
  RDB_ERROR_CHECK(
      forPeersCount<kDbOperation::kPut>(common, peer.isSyncingPeer()));

  /// Store address
  common.valueBuffer().assign(peer.address());
  RDB_ERROR_CHECK(
      forPeerAddress<kDbOperation::kPut>(common, pk, peer.isSyncingPeer()));

  /// Store TLS if present
  if (peer.tlsCertificate().has_value()) {
    common.valueBuffer().assign(peer.tlsCertificate().value());
    RDB_ERROR_CHECK(
        forPeerTLS<kDbOperation::kPut>(common, pk, peer.isSyncingPeer()));
  }

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::AddSignatory &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());

  if (do_validation) {
    GrantablePermissionSet granted_account_permissions;
    RDB_TRY_GET_VALUE(
        opt_permissions,
        forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
            common,
            creator_account_name,
            creator_domain_id,
            command.accountId()));
    if (opt_permissions)
      granted_account_permissions = *opt_permissions;

    if (creator_account_id == command.accountId()) {
      RDB_ERROR_CHECK(
          checkPermissions(creator_permissions, {Role::kAddSignatory}));
    } else {
      RDB_ERROR_CHECK(checkGrantablePermissions(creator_permissions,
                                                granted_account_permissions,
                                                Grantable::kAddMySignatory));
    }
  }

  RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustExist>(
      common, account_name, domain_id));

  std::string pk;
  toLowerAppend(command.pubkey(), pk);

  if (auto result = forSignatory<kDbOperation::kCheck, kDbEntry::kMustNotExist>(
          common, account_name, domain_id, pk);
      expected::hasError(result))
    return makeError<void>(command_error::add_signatory::kAlreadyExists,
                           "Signatory must not exist.");

  common.valueBuffer().clear();
  RDB_ERROR_CHECK(
      forSignatory<kDbOperation::kPut>(common, account_name, domain_id, pk));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::AppendRole &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());
  auto const &role_name = command.roleName();

  if (do_validation) {
    RDB_ERROR_CHECK(checkPermissions(creator_permissions, {Role::kAppendRole}));

    RDB_TRY_GET_VALUE(
        opt_permissions,
        forRole<kDbOperation::kGet, kDbEntry::kMustExist>(common, role_name));
    if (!opt_permissions->isSubsetOf(creator_permissions))
      return makeError<void>(command_error::kNoPermissions,
                             "Insufficient permissions");
  }

  RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustExist>(
      common, account_name, domain_id));

  // Account must not have role, else return error.
  RDB_ERROR_CHECK(forAccountRole<kDbOperation::kCheck, kDbEntry::kMustNotExist>(
      common, account_name, domain_id, role_name));

  common.valueBuffer() = "";
  RDB_ERROR_CHECK(forAccountRole<kDbOperation::kPut>(
      common, account_name, domain_id, role_name));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::CallEngine &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType cmd_index,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  if (!vm_caller_)
    return makeError<void>(command_error::kInternalError,
                           "Engine is not configured.");

  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);

  GrantablePermissionSet granted_account_permissions;
  RDB_TRY_GET_VALUE(
      opt_permissions,
      forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
          common, creator_account_name, creator_domain_id, command.caller()));
  if (opt_permissions)
    granted_account_permissions = *opt_permissions;

  if (do_validation)
    RDB_ERROR_CHECK(checkPermissions(creator_permissions,
                                     granted_account_permissions,
                                     Role::kCallEngine,
                                     Grantable::kCallEngineOnMyBehalf));

  RocksdbBurrowStorage burrow_storage(common, tx_hash, cmd_index);
  return vm_caller_->get()
      .call(
          tx_hash,
          cmd_index,
          shared_model::interface::types::EvmCodeHexStringView{command.input()},
          command.caller(),
          command.callee()
              ? std::optional<shared_model::interface::types::
                                  EvmCalleeHexStringView>{command.callee()
                                                              ->get()}
              : std::optional<shared_model::interface::types::
                                  EvmCalleeHexStringView>{std::nullopt},
          burrow_storage,
          *this,
          *specific_query_executor_)
      .match(
          [&](const auto &value) -> RocksDbCommandExecutor::ExecutionResult {
            if (!burrow_storage.getCallId())
              if (auto result = burrow_storage.initCallId();
                  expected::hasError(result))
                return makeError<void>(command_error::kInternalError,
                                       "initCallId error: {}",
                                       result.assumeError());

            assert(burrow_storage.getCallId());
            if (command.callee()) {
              common.valueBuffer() = *command.callee();
              common.valueBuffer() += '|';
              if (value.value)
                common.valueBuffer() += *value.value;
              if (auto result = forCallEngineCallResponse<kDbOperation::kPut>(
                      common, *burrow_storage.getCallId());
                  expected::hasError(result))
                return makeError<void>(
                    result.assumeError().code,
                    "CallEngineResponse: {}",
                    result.assumeError().description);
            } else {
              if (value.value)
                common.valueBuffer() = *value.value;
              if (auto result = forCallEngineDeploy<kDbOperation::kPut>(
                      common, *burrow_storage.getCallId());
                  expected::hasError(result))
                return makeError<void>(
                    result.assumeError().code,
                    "CallEngineDeploy: {}",
                    result.assumeError().description);
            }

            return {};
          },
          [](auto &&error) -> RocksDbCommandExecutor::ExecutionResult {
            return makeError<void>(3, "CallEngine: {}", std::move(error.error));
          });
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::CompareAndSetAccountDetail &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());

  if (do_validation) {
    // reading the old value requires the same detail-read permission as
    // GetAccountDetail
    RDB_ERROR_CHECK(checkPermissions(domain_id,
                                     creator_domain_id,
                                     command.accountId(),
                                     creator_account_id,
                                     creator_permissions,
                                     Role::kGetAllAccDetail,
                                     Role::kGetDomainAccDetail,
                                     Role::kGetMyAccDetail));

    if (command.accountId() != creator_account_id) {
      GrantablePermissionSet granted_account_permissions;
      RDB_TRY_GET_VALUE(
          opt_permissions,
          forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
              common,
              creator_account_name,
              creator_domain_id,
              command.accountId()));
      if (opt_permissions)
        granted_account_permissions = *opt_permissions;

      RDB_ERROR_CHECK(checkPermissions(creator_permissions,
                                       granted_account_permissions,
                                       Role::kSetDetail,
                                       Grantable::kSetMyAccountDetail));
    }
  }

  std::string_view const creator_id = !creator_account_id.empty()
      ? creator_account_id
      : std::string_view{"genesis"};

  RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustExist>(
      common, account_name, domain_id));

  RDB_TRY_GET_VALUE(
      opt_detail,
      forAccountDetail<kDbOperation::kGet, kDbEntry::kCanExist>(
          common, account_name, domain_id, creator_id, command.key()));

  bool const eq = (command.oldValue() && opt_detail)
      ? *opt_detail == *command.oldValue()
      : false;
  bool const same =
      command.checkEmpty() ? !command.oldValue() && !opt_detail : !opt_detail;

  if (eq || same) {
    RDB_TRY_GET_VALUE(
        opt_detail,
        forAccountDetail<kDbOperation::kGet, kDbEntry::kCanExist>(
            common,
            account_name,
            domain_id,
            !creator_account_id.empty() ? creator_account_id : "genesis",
            command.key()));

    common.valueBuffer().assign(command.value());
    RDB_ERROR_CHECK(forAccountDetail<kDbOperation::kPut>(
        common, account_name, domain_id, creator_id, command.key()));

    if (!opt_detail) {
      RDB_TRY_GET_VALUE(
          opt_acc_details_count,
          forAccountDetailsCount<kDbOperation::kGet, kDbEntry::kCanExist>(
              common, account_name, domain_id));
      const uint64_t count =
          opt_acc_details_count ? *opt_acc_details_count : 0ull;

      common.encode(count + 1ull);
      RDB_ERROR_CHECK(forAccountDetailsCount<kDbOperation::kPut>(
          common, account_name, domain_id));
    }

    return {};
  }

  return makeError<void>(command_error::compare_and_set_account_detail::kNoMatchValue, "Old value incorrect");
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::CreateAccount &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &account_name = command.accountName();
  auto const &domain_id = command.domainId();
  std::string pubkey;

  if (do_validation)
    RDB_ERROR_CHECK(
        checkPermissions(creator_permissions, {Role::kCreateAccount}));

  // check if domain exists
  RDB_TRY_GET_VALUE(
      opt_default_role,
      forDomain<kDbOperation::kGet, kDbEntry::kMustExist>(common, domain_id));
  std::string default_role(*opt_default_role);

  RDB_TRY_GET_VALUE(
      opt_permissions,
      forRole<kDbOperation::kGet, kDbEntry::kMustExist>(common, default_role));

  if (do_validation && !opt_permissions->isSubsetOf(creator_permissions))
    return makeError<void>(command_error::kNoPermissions,
                           "Insufficient permissions");

  common.valueBuffer() = "";
  RDB_ERROR_CHECK(forAccountRole<kDbOperation::kPut>(
      common, account_name, domain_id, default_role));

  // check if account already exists
  if (do_validation)
    RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustNotExist>(
        common, account_name, domain_id));

  common.valueBuffer() = "";
  RDB_ERROR_CHECK(forSignatory<kDbOperation::kPut>(
      common,
      account_name,
      domain_id,
      toLowerAppend(command.pubkey(), pubkey)));

  common.encode(1);
  RDB_ERROR_CHECK(
      forQuorum<kDbOperation::kPut>(common, account_name, domain_id));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::CreateAsset &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &domain_id = command.domainId();
  auto const &asset_name = command.assetName();

  if (do_validation) {
    RDB_ERROR_CHECK(
        checkPermissions(creator_permissions, {Role::kCreateAsset}));

    // check if asset already exists
    RDB_ERROR_CHECK(forAsset<kDbOperation::kCheck, kDbEntry::kMustNotExist>(
        common, asset_name, domain_id));

    // check if domain exists
    RDB_ERROR_CHECK(forDomain<kDbOperation::kCheck, kDbEntry::kMustExist>(
        common, domain_id));
  }

  common.encode(command.precision());
  RDB_ERROR_CHECK(forAsset<kDbOperation::kPut>(common, asset_name, domain_id));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::CreateDomain &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &domain_id = command.domainId();
  auto const &default_role = command.userDefaultRole();

  if (do_validation) {
    // no privilege escalation check here
    RDB_ERROR_CHECK(
        checkPermissions(creator_permissions, {Role::kCreateDomain}));

    // check if domain already exists - map to the documented
    // create_domain::kAlreadyExists (3), not the generic storage code
    if (auto result = forDomain<kDbOperation::kCheck, kDbEntry::kMustNotExist>(
            common, domain_id);
        expected::hasError(result)) {
      if (result.assumeError().code == DbErrorCode::kMustNotExist) {
        return makeError<void>(command_error::create_domain::kAlreadyExists,
                               "Domain already exists.");
      }
      return result.assumeError();
    }

    // check if role exists - map to documented
    // create_domain::kNoDefaultRole (4)
    if (auto result = forRole<kDbOperation::kCheck, kDbEntry::kMustExist>(
            common, default_role);
        expected::hasError(result)) {
      if (result.assumeError().code == DbErrorCode::kNotFound) {
        return makeError<void>(command_error::create_domain::kNoDefaultRole,
                               "Default role does not exist.");
      }
      return result.assumeError();
    }
  }

  uint64_t domains_count = 0ull;
  if (auto result =
          forDomainsTotalCount<kDbOperation::kGet, kDbEntry::kCanExist>(common);
      expected::hasValue(result) && result.assumeValue())
    domains_count = *result.assumeValue();

  common.encode(domains_count + 1ull);
  forDomainsTotalCount<kDbOperation::kPut>(common);

  common.valueBuffer().assign(default_role);
  RDB_ERROR_CHECK(forDomain<kDbOperation::kPut>(common, domain_id));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::CreateRole &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &role_name = command.roleName();
  auto role_permissions = command.rolePermissions();
  if (role_permissions.isSet(Role::kRoot))
    role_permissions.setAll();

  if (do_validation) {
    RDB_ERROR_CHECK(checkPermissions(creator_permissions, {Role::kCreateRole}));

    if (!role_permissions.isSubsetOf(creator_permissions))
      return makeError<void>(command_error::kNoPermissions,
                             "Insufficient permissions");
  }

  // check if role already exists
  if (auto result = forRole<kDbOperation::kCheck, kDbEntry::kMustNotExist>(
          common, role_name);
      expected::hasError(result))
    return makeError<void>(command_error::create_role::kAlreadyExists, "Already exists.");

  common.valueBuffer().assign(role_permissions.toBitstring());
  RDB_ERROR_CHECK(forRole<kDbOperation::kPut>(common, role_name));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::DetachRole &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());
  auto const &role_name = command.roleName();

  if (do_validation)
    RDB_ERROR_CHECK(checkPermissions(creator_permissions, {Role::kDetachRole}));

  RDB_ERROR_CHECK(
      forRole<kDbOperation::kCheck, kDbEntry::kMustExist>(common, role_name));

  if (do_validation)
    RDB_ERROR_CHECK(forAccountRole<kDbOperation::kCheck, kDbEntry::kMustExist>(
        common, account_name, domain_id, role_name));

  RDB_ERROR_CHECK(forAccountRole<kDbOperation::kDel, kDbEntry::kCanExist>(
      common, account_name, domain_id, role_name));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::GrantPermission &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());

  auto const granted_perm = command.permissionName();
  auto const required_perm =
      shared_model::interface::permissions::permissionFor(granted_perm);

  if (do_validation) {
    RDB_ERROR_CHECK(checkPermissions(creator_permissions, {required_perm}));

    // check if account exists
    RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustExist>(
        common, account_name, domain_id));
  }

  GrantablePermissionSet granted_account_permissions;
  RDB_TRY_GET_VALUE(
      opt_permissions,
      forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
          common, account_name, domain_id, creator_account_id));
  if (opt_permissions)
    granted_account_permissions = *opt_permissions;

  // check if already granted
  if (granted_account_permissions.isSet(granted_perm))
    return makeError<void>(command_error::rocksdb_backend::kPermissionIsAlreadySet,
                           "Permission is already set.");

  granted_account_permissions.set(granted_perm);
  common.valueBuffer().assign(granted_account_permissions.toBitstring());
  RDB_ERROR_CHECK(
      forGrantablePermissions<kDbOperation::kPut, kDbEntry::kMustExist>(
          common, account_name, domain_id, creator_account_id));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::RemovePeer &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  if (command.pubkey().empty())
    return makeError<void>(command_error::rocksdb_backend::kPublicKeyIsEmpty, "Pubkey empty.");

  if (do_validation)
    RDB_ERROR_CHECK(checkPermissions(creator_permissions,
                                     {Role::kAddPeer, Role::kRemovePeer}));

  std::string pk;
  toLowerAppend(command.pubkey(), pk);

  bool syncing_node = false;
  auto res = forPeerAddress<kDbOperation::kCheck, kDbEntry::kMustExist>(
      common, pk, syncing_node);
  if (expected::hasError(res)) {
    syncing_node = true;
    if (res = forPeerAddress<kDbOperation::kCheck, kDbEntry::kMustExist>(
            common, pk, syncing_node);
        expected::hasError(res))
      return res.assumeError();
  }

  RDB_TRY_GET_VALUE(opt_peers_count,
                    forPeersCount<kDbOperation::kGet, kDbEntry::kMustExist>(
                        common, syncing_node));
  if (*opt_peers_count == 1ull)
    return makeError<void>(
        command_error::remove_peer::kTooFewPeers, "Can not remove last peer {}.", pk);

  common.encode(*opt_peers_count - 1ull);
  RDB_ERROR_CHECK(forPeersCount<kDbOperation::kPut>(common, syncing_node));

  RDB_ERROR_CHECK(forPeerAddress<kDbOperation::kDel, kDbEntry::kCanExist>(
      common, pk, syncing_node));
  RDB_ERROR_CHECK(forPeerTLS<kDbOperation::kDel, kDbEntry::kCanExist>(
      common, pk, syncing_node));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::RemoveSignatory &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());

  uint64_t quorum;
  if (auto result = forQuorum<kDbOperation::kGet, kDbEntry::kMustExist>(
          common, account_name, domain_id);
      expected::hasError(result))
    return makeError<void>(command_error::remove_signatory::kNoSuchAccount,
                           std::move(result.assumeError()));
  else
    quorum = *result.assumeValue();

  if (do_validation) {
    GrantablePermissionSet granted_account_permissions;
    RDB_TRY_GET_VALUE(
        opt_permissions,
        forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
            common,
            creator_account_name,
            creator_domain_id,
            command.accountId()));
    if (opt_permissions)
      granted_account_permissions = *opt_permissions;

    if (creator_account_id == command.accountId()) {
      RDB_ERROR_CHECK(
          checkPermissions(creator_permissions, {Role::kRemoveSignatory}));
    } else {
      RDB_ERROR_CHECK(checkGrantablePermissions(creator_permissions,
                                                granted_account_permissions,
                                                Grantable::kRemoveMySignatory));
    }
  }

  std::string pk;
  toLowerAppend(command.pubkey(), pk);

  if (auto result = forSignatory<kDbOperation::kCheck, kDbEntry::kMustExist>(
          common, account_name, domain_id, pk);
      expected::hasError(result))
    return makeError<void>(command_error::remove_signatory::kNoSuchSignatory,
                           std::move(result.assumeError()));

  uint64_t counter = 0;
  auto status = enumerateKeys(common,
                              [&](auto key) {
                                ++counter;
                                return true;
                              },
                              RocksDBPort::ColumnFamilyType::kWsv,
                              fmtstrings::kPathSignatories,
                              domain_id,
                              account_name);

  if (counter <= quorum)
    return makeError<void>(
        command_error::remove_signatory::kQuorumTooHigh,
        "Remove signatory {} for account {} with quorum {} failed.",
        pk,
        command.accountId(),
        quorum);

  RDB_ERROR_CHECK(forSignatory<kDbOperation::kDel, kDbEntry::kCanExist>(
      common, account_name, domain_id, pk));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::RevokePermission &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());
  auto const revoked_perm = command.permissionName();

  if (do_validation) {
    // check if account exists
    RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustExist>(
        common, account_name, domain_id));
  }

  GrantablePermissionSet granted_account_permissions;
  RDB_TRY_GET_VALUE(
      opt_permissions,
      forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
          common, account_name, domain_id, creator_account_id));
  if (opt_permissions)
    granted_account_permissions = *opt_permissions;

  // check if not granted
  if (!granted_account_permissions.isSet(revoked_perm))
    return makeError<void>(command_error::kNoPermissions, "Permission not set");

  granted_account_permissions.unset(revoked_perm);
  common.valueBuffer().assign(granted_account_permissions.toBitstring());
  RDB_ERROR_CHECK(
      forGrantablePermissions<kDbOperation::kPut, kDbEntry::kMustExist>(
          common, account_name, domain_id, creator_account_id));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::SetAccountDetail &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());

  if (do_validation) {
    if (command.accountId() != creator_account_id) {
      GrantablePermissionSet granted_account_permissions;
      RDB_TRY_GET_VALUE(
          opt_permissions,
          forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
              common,
              creator_account_name,
              creator_domain_id,
              command.accountId()));
      if (opt_permissions)
        granted_account_permissions = *opt_permissions;

      RDB_ERROR_CHECK(checkPermissions(creator_permissions,
                                       granted_account_permissions,
                                       Role::kSetDetail,
                                       Grantable::kSetMyAccountDetail));
    }

    // check if account exists
    RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustExist>(
        common, account_name, domain_id));
  }

  RDB_TRY_GET_VALUE(
      opt_detail,
      forAccountDetail<kDbOperation::kGet, kDbEntry::kCanExist>(
          common,
          account_name,
          domain_id,
          !creator_account_id.empty() ? creator_account_id : "genesis",
          command.key()));

  common.valueBuffer().assign(command.value());
  RDB_ERROR_CHECK(forAccountDetail<kDbOperation::kPut>(
      common,
      account_name,
      domain_id,
      !creator_account_id.empty() ? creator_account_id : "genesis",
      command.key()));

  if (!opt_detail) {
    RDB_TRY_GET_VALUE(
        opt_acc_details_count,
        forAccountDetailsCount<kDbOperation::kGet, kDbEntry::kCanExist>(
            common, account_name, domain_id));
    const uint64_t count =
        opt_acc_details_count ? *opt_acc_details_count : 0ull;

    common.encode(count + 1ull);
    RDB_ERROR_CHECK(forAccountDetailsCount<kDbOperation::kPut>(
        common, account_name, domain_id));
  }

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::SetQuorum &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);
  auto const &[account_name, domain_id] = staticSplitId<2>(command.accountId());

  if (do_validation) {
    // check if account exists
    RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustExist>(
        common, account_name, domain_id));

    GrantablePermissionSet granted_account_permissions;
    RDB_TRY_GET_VALUE(
        opt_permissions,
        forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
            common,
            creator_account_name,
            creator_domain_id,
            command.accountId()));

    if (opt_permissions)
      granted_account_permissions = *opt_permissions;

    RDB_ERROR_CHECK(checkPermissions(creator_permissions,
                                     granted_account_permissions,
                                     Role::kSetQuorum,
                                     Grantable::kSetMyQuorum));
  }

  /// TODO(iceseer): check if is better to store addition value with counter
  int counter = 0;
  auto status = enumerateKeys(common,
                              [&](auto key) {
                                ++counter;
                                return true;
                              },
                              RocksDBPort::ColumnFamilyType::kWsv,
                              fmtstrings::kPathSignatories,
                              domain_id,
                              account_name);

  if (command.newQuorum() > counter)
    return makeError<void>(command_error::set_quorum::kInvalidQuorum,
                           "Quorum value more than signatories. {}",
                           command.toString());

  common.encode(command.newQuorum());
  RDB_ERROR_CHECK(
      forQuorum<kDbOperation::kPut>(common, account_name, domain_id));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::SubtractAssetQuantity &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  // TODO(iceseer): fix the case there will be no delimiter
  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);
  auto const &[asset_name, domain_id] = staticSplitId<2>(command.assetId());
  auto const &amount = command.amount();

  if (do_validation)
    RDB_ERROR_CHECK(checkPermissions(domain_id,
                                     creator_domain_id,
                                     creator_permissions,
                                     Role::kSubtractAssetQty,
                                     Role::kSubtractDomainAssetQty));

  // check if asset exists
  RDB_TRY_GET_VALUE(opt_result,
                    forAsset<kDbOperation::kGet, kDbEntry::kMustExist>(
                        common, asset_name, domain_id));

  if (*opt_result < command.amount().precision())
    return makeError<void>(
        3,
        "Invalid precision of asset: {} from: {}. Expected: {}, but got: {}",
        command.assetId(),
        creator_account_id,
        *opt_result,
        command.amount().precision());

  shared_model::interface::Amount result(*opt_result);
  RDB_TRY_GET_VALUE(
      opt_amount,
      forAccountAsset<kDbOperation::kGet, kDbEntry::kCanExist>(
          common, creator_account_name, creator_domain_id, command.assetId()));
  if (opt_amount)
    result = std::move(*opt_amount);

  result -= amount;
  common.valueBuffer().assign(result.toStringRepr());
  if (common.valueBuffer()[0] == 'N')
    return makeError<void>(command_error::subtract_asset_quantity::kNegativeQuantity,
                           "Invalid {} amount {} from {}",
                           command.toString(),
                           result.toString(),
                           creator_account_id);

  RDB_ERROR_CHECK(forAccountAsset<kDbOperation::kPut>(
      common, creator_account_name, creator_domain_id, command.assetId()));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::TransferAsset &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &tx_hash,
    shared_model::interface::types::CommandIndexType /*cmd_index*/,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  auto const &[creator_account_name, creator_domain_id] =
      staticSplitId<2>(creator_account_id);
  auto const &[source_account_name, source_domain_id] =
      staticSplitId<2>(command.srcAccountId());
  auto const &[destination_account_name, destination_domain_id] =
      staticSplitId<2>(command.destAccountId());
  auto const &[asset_name, domain_id] = staticSplitId<2>(command.assetId());
  auto const &amount = command.amount();
  auto const &description = command.description();

  // check if destination account exists
  RDB_ERROR_CHECK(forAccount<kDbOperation::kGet, kDbEntry::kMustExist>(
      common, destination_account_name, destination_domain_id));

  // check if source account exists
  RDB_ERROR_CHECK(forAccount<kDbOperation::kCheck, kDbEntry::kMustExist>(
      common, source_account_name, source_domain_id));

  if (do_validation) {
    // get account permissions
    RDB_TRY_GET_VALUE(
        destination_permissions,
        accountPermissions(
            common, destination_account_name, destination_domain_id));
    if (!destination_permissions.isSet(Role::kReceive))
      return makeError<void>(command_error::kNoPermissions,
                             "Not enough permissions. {}",
                             command.toString());

    if (command.srcAccountId() != creator_account_id) {
      GrantablePermissionSet granted_account_permissions;
      RDB_TRY_GET_VALUE(
          opt_permissions,
          forGrantablePermissions<kDbOperation::kGet, kDbEntry::kCanExist>(
              common,
              creator_account_name,
              creator_domain_id,
              command.srcAccountId()));

      if (opt_permissions)
        granted_account_permissions = *opt_permissions;

      RDB_ERROR_CHECK(checkGrantablePermissions(creator_permissions,
                                granted_account_permissions,
                                Grantable::kTransferMyAssets));
    } else
      RDB_ERROR_CHECK(checkPermissions(creator_permissions, {Role::kTransfer}));

    // check if asset exists
    RDB_ERROR_CHECK(forAsset<kDbOperation::kCheck, kDbEntry::kMustExist>(
        common, asset_name, domain_id));

    auto status = common.get(RocksDBPort::ColumnFamilyType::kWsv,
                             fmtstrings::kSetting,
                             iroha::ametsuchi::kMaxDescriptionSizeKey);
    RDB_ERROR_CHECK(canExist(
        status, [&] { return std::format("Max description size key"); }));

    if (status.ok()) {
      uint64_t max_description_size = 0;
      common.decode(max_description_size);
      if (description.size() > max_description_size)
        return makeError<void>(command_error::transfer_asset::kDescriptionTooLong,
                               "Too big description");
    }
  }

  RDB_TRY_GET_VALUE(
      opt_source_balance,
      forAccountAsset<kDbOperation::kGet, kDbEntry::kMustExist>(
          common, source_account_name, source_domain_id, command.assetId()));
  shared_model::interface::Amount source_balance(
      std::move(*opt_source_balance));

  source_balance -= amount;
  if (source_balance.toStringRepr()[0] == 'N')
    return makeError<void>(command_error::transfer_asset::kNotEnoughBalance, "Not enough assets");

  RDB_TRY_GET_VALUE(
      opt_account_asset_size,
      forAccountAssetSize<kDbOperation::kGet, kDbEntry::kCanExist>(
          common, destination_account_name, destination_domain_id));
  uint64_t account_asset_size =
      opt_account_asset_size ? *opt_account_asset_size : 0ull;

  shared_model::interface::Amount destination_balance(
      source_balance.precision());

  RDB_TRY_GET_VALUE(opt_amount,
                    forAccountAsset<kDbOperation::kGet, kDbEntry::kCanExist>(
                        common,
                        destination_account_name,
                        destination_domain_id,
                        command.assetId()));

  if (opt_amount)
    destination_balance = *opt_amount;
  else
    ++account_asset_size;

  destination_balance += amount;
  if (destination_balance.toStringRepr()[0] == 'N')
    return makeError<void>(command_error::transfer_asset::kQuantityOverflow, "Incorrect balance");

  common.valueBuffer().assign(source_balance.toStringRepr());
  RDB_ERROR_CHECK(forAccountAsset<kDbOperation::kPut>(
      common, source_account_name, source_domain_id, command.assetId()));

  common.valueBuffer().assign(destination_balance.toStringRepr());
  RDB_ERROR_CHECK(forAccountAsset<kDbOperation::kPut>(common,
                                                      destination_account_name,
                                                      destination_domain_id,
                                                      command.assetId()));

  common.encode(account_asset_size);
  RDB_ERROR_CHECK(forAccountAssetSize<kDbOperation::kPut>(
      common, destination_account_name, destination_domain_id));

  return {};
}

RocksDbCommandExecutor::ExecutionResult RocksDbCommandExecutor::operator()(
    RocksDbCommon &common,
    const shared_model::interface::SetSettingValue &command,
    const shared_model::interface::types::AccountIdType &creator_account_id,
    const std::string &,
    shared_model::interface::types::CommandIndexType,
    bool do_validation,
    shared_model::interface::RolePermissionSet const &creator_permissions) {
  if (do_validation) {
    // when we decide to allow settings updates, we just add permissions
    return makeError<void>(
        command_error::kNoPermissions,
        "Currently SetSettingValue is only allowed in genesis block.");
  }

  auto const &key = command.key();
  auto const &value = command.value();

  common.valueBuffer().assign(value);
  RDB_ERROR_CHECK(forSettings<kDbOperation::kPut>(common, key));

  return {};
}
