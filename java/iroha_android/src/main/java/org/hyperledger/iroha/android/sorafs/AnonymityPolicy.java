package org.hyperledger.iroha.android.sorafs;

/**
 * Staged preference over the post-quantum capabilities that providers advertise.
 *
 * <p>This mirrors {@code iroha_service_model::soranet::AnonymityPolicy}. The labels establish
 * neither anonymity nor a SoraNet route, and they never prohibit direct transport. Use {@link
 * TransportPolicy#SORANET_STRICT} to prohibit it.
 */
public enum AnonymityPolicy {
  /** Prefer at least one provider that advertises a PQ-capable guard. */
  ANON_GUARD_PQ("anon-guard-pq"),
  /** Prefer PQ support on a majority of the selected SoraNet providers. */
  ANON_MAJORITY_PQ("anon-majority-pq"),
  /** Prefer providers that advertise strict PQ support. Transport policy controls fallback. */
  ANON_STRICT_PQ("anon-strict-pq");

  private final String label;

  AnonymityPolicy(final String label) {
    this.label = label;
  }

  public String label() {
    return label;
  }

  /**
   * Parse one exact canonical V1 policy label. Returns {@code null} for every alias or unknown
   * value.
   */
  public static AnonymityPolicy fromLabel(final String raw) {
    if (raw == null) {
      return null;
    }
    return switch (raw) {
      case "anon-guard-pq" -> ANON_GUARD_PQ;
      case "anon-majority-pq" -> ANON_MAJORITY_PQ;
      case "anon-strict-pq" -> ANON_STRICT_PQ;
      default -> null;
    };
  }
}
