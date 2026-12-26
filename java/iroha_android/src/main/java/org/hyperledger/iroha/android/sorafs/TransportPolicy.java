package org.hyperledger.iroha.android.sorafs;

/**
 * Transport policy carried by a gateway fetch request.
 *
 * <p>The enum mirrors {@code iroha_service_model::soranet::TransportPolicy}. The gateway client in
 * this SDK has no SoraNet transport.
 */
public enum TransportPolicy {
  /**
   * Prefer providers that advertise SoraNet support and allow direct transport. This SDK's gateway
   * client always sends these requests over direct HTTPS.
   */
  SORANET_FIRST("soranet-first"),
  /** Require an established SoraNet route. The gateway client refuses these requests unsent. */
  SORANET_STRICT("soranet-strict"),
  /** Use direct transport only. */
  DIRECT_ONLY("direct-only");

  private final String label;

  TransportPolicy(final String label) {
    this.label = label;
  }

  /**
     * Canonical lowercase label used by the CLI/SDKs.
     *
     * @return label string (e.g. {@code soranet-first}).
     */
  public String label() {
    return label;
  }

  /**
   * Parse one exact canonical V1 policy label. Returns {@code null} when the input does not match a
   * known policy byte-for-byte.
   */
  public static TransportPolicy fromLabel(final String raw) {
    if (raw == null) {
      return null;
    }
    return switch (raw) {
      case "soranet-first" -> SORANET_FIRST;
      case "soranet-strict" -> SORANET_STRICT;
      case "direct-only" -> DIRECT_ONLY;
      default -> null;
    };
  }
}
