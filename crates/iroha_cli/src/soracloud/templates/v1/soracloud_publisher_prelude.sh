: "${TORII_URL:?Set TORII_URL to the Torii base URL, for example http://127.0.0.1:8080}"
: "${SORAFS_RETENTION_EPOCH:?Set SORAFS_RETENTION_EPOCH to the exact Unix-second SoraFS retention boundary and reuse it for retries}"
: "${IROHA_CONFIG:?Set IROHA_CONFIG to the absolute path of the client configuration that signs this release}"
: "${IROHA_FEE_PAYER:?Set IROHA_FEE_PAYER to authority, or to sponsor with IROHA_FEE_PROGRAM and IROHA_FEE_PROGRAM_REVISION}"

if [[ "$IROHA_CONFIG" != /* || ! -f "$IROHA_CONFIG" ]]; then
  echo "IROHA_CONFIG must be the absolute path of an existing client configuration" >&2
  exit 1
fi
IROHA_CMD+=(--config "$IROHA_CONFIG" --fee-payer "$IROHA_FEE_PAYER")
case "$IROHA_FEE_PAYER" in
  authority) ;;
  sponsor)
    : "${IROHA_FEE_PROGRAM:?Set IROHA_FEE_PROGRAM to the exact sponsor program ID}"
    : "${IROHA_FEE_PROGRAM_REVISION:?Set IROHA_FEE_PROGRAM_REVISION to the exact sponsor program revision}"
    IROHA_CMD+=(--fee-program "$IROHA_FEE_PROGRAM" --fee-program-revision "$IROHA_FEE_PROGRAM_REVISION")
    ;;
  *)
    echo "IROHA_FEE_PAYER must be authority or sponsor" >&2
    exit 1
    ;;
esac
PUBLISH_ARGS=(--torii-url "$TORII_URL" --sorafs-retention-epoch "$SORAFS_RETENTION_EPOCH")
if [[ -n "${API_TOKEN_FILE:-}" ]]; then
  PUBLISH_ARGS+=(--api-token-file "$API_TOKEN_FILE")
fi
