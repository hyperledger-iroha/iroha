/**
 * Copyright Soramitsu Co., Ltd. All Rights Reserved.
 * SPDX-License-Identifier: Apache-2.0
 */

#ifndef IROHA_CLI_INTERACTIVE_PROTO_JSON_IO_HPP
#define IROHA_CLI_INTERACTIVE_PROTO_JSON_IO_HPP

#include <google/protobuf/util/json_util.h>
#include <string>

#include "common/result.hpp"

namespace iroha_cli {
  namespace interactive {

    /**
     * Serialize a signed protobuf object (transaction or query) to JSON
     * without going through the lossy model converters: the legacy
     * proto -> model -> JSON path can reorder repeated fields (e.g.
     * role permissions) or drop fields (e.g. query pagination), which
     * would invalidate the signature over the original payload.
     *
     * The result is verified by parsing it back and comparing the
     * serialized bytes, so a file is only produced when the JSON
     * round-trips to the exact signed payload.
     *
     * @tparam ProtoMessage protobuf message type
     * @param message signed protobuf object
     * @return JSON string, or an error if conversion is not lossless
     */
    template <typename ProtoMessage>
    iroha::expected::Result<std::string, std::string>
    serializeSignedProtoToJson(const ProtoMessage &message) {
      std::string json;
      auto status =
          google::protobuf::util::MessageToJsonString(message, &json);
      if (not status.ok()) {
        return iroha::expected::makeError(
            std::string("Cannot serialize to JSON: ") +
            std::string(status.message()));
      }

      ProtoMessage roundtrip;
      status = google::protobuf::util::JsonStringToMessage(json, &roundtrip);
      if (not status.ok() ||
          roundtrip.SerializeAsString() != message.SerializeAsString()) {
        return iroha::expected::makeError(
            "JSON representation does not preserve the signed payload");
      }
      return iroha::expected::makeValue(std::move(json));
    }

  }  // namespace interactive
}  // namespace iroha_cli

#endif  // IROHA_CLI_INTERACTIVE_PROTO_JSON_IO_HPP
