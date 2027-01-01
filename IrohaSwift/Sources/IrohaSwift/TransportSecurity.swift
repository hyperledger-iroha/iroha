import Foundation

/// Refuses every redirect. `URLSession` drops only `Authorization` on a redirect to another
/// host: it forwards the other credential headers there and resends a 307 or 308 body.
final class ToriiRejectRedirectTaskDelegate: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    static let shared = ToriiRejectRedirectTaskDelegate()

    func urlSession(_ session: URLSession,
                    task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

enum IrohaTransportSecurity {
    private static let credentialHeaders: Set<String> = [
        "authorization",
        "x-api-token",
        "x-account-id",
        "x-dataspace-id",
        "x-iroha-account",
        "x-iroha-signature",
        "x-iroha-timestamp-ms",
        "x-iroha-nonce",
        "x-iroha-public-key",
        "x-iroha-witness",
        "x-iroha-onboarding-token",
        "x-iroha-operator-public-key",
        "x-iroha-operator-timestamp-ms",
        "x-iroha-operator-nonce",
        "x-iroha-operator-signature"
    ]
    private static let sensitiveBodyFields: [String] = [
        "\"private_key\"",
        "\"seed_hex\"",
        "\"seed_b64\"",
        "\"seed_base64\"",
        "\"key_seed_hex\"",
        "\"key_seed_b64\""
    ]

    static func httpViolation(context: String,
                              baseURL: URL,
                              targetURL: URL,
                              headers: [String: String],
                              body: Data?) -> String? {
        let sensitive = containsCredentialHeaders(headers) || bodyContainsSensitiveMaterial(body)
        guard sensitive else { return nil }

        let targetScheme = normalizedScheme(targetURL)
        guard targetScheme == "https" else {
            return "\(context) refuses insecure transport over \(renderedScheme(targetURL)); use https."
        }

        guard normalizedScheme(baseURL) == targetScheme else {
            return "\(context) refuses sensitive requests over mismatched scheme \(renderedScheme(targetURL)); use relative paths derived from the configured base URL."
        }

        guard sameAuthority(baseURL, targetURL, defaultPortScheme: "https") else {
            let host = targetURL.host ?? targetURL.absoluteString
            return "\(context) refuses sensitive requests to mismatched host \(host); use relative paths on the configured base URL."
        }

        return nil
    }

    static func webSocketViolation(context: String,
                                   baseURL: URL,
                                   targetURL: URL,
                                   hasCredentials: Bool) -> String? {
        guard hasCredentials else { return nil }

        let expectedScheme = expectedWebSocketScheme(for: baseURL)
        let targetScheme = normalizedScheme(targetURL)
        guard targetScheme == expectedScheme else {
            return "\(context) refuses credentialed WebSocket requests over mismatched scheme \(renderedScheme(targetURL)); use \(expectedScheme) URLs derived from the configured base URL."
        }

        guard sameAuthority(baseURL, targetURL, defaultPortScheme: expectedScheme) else {
            let host = targetURL.host ?? targetURL.absoluteString
            return "\(context) refuses credentialed WebSocket requests to mismatched host \(host); use the configured base URL host."
        }

        guard targetScheme == "wss" else {
            return "\(context) refuses insecure WebSocket protocol \(renderedScheme(targetURL)); use wss."
        }

        return nil
    }

    private static func containsCredentialHeaders(_ headers: [String: String]) -> Bool {
        headers.keys.contains { credentialHeaders.contains($0.lowercased()) }
    }

    private static func bodyContainsSensitiveMaterial(_ body: Data?) -> Bool {
        guard let body, !body.isEmpty else { return false }
        guard let rendered = String(data: body, encoding: .utf8)?.lowercased() else { return false }
        return sensitiveBodyFields.contains { rendered.contains($0) }
    }

    private static func expectedWebSocketScheme(for baseURL: URL) -> String {
        switch normalizedScheme(baseURL) {
        case "https", "wss":
            return "wss"
        default:
            return "ws"
        }
    }

    private static func normalizedScheme(_ url: URL) -> String {
        (url.scheme ?? "").lowercased()
    }

    private static func renderedScheme(_ url: URL) -> String {
        let scheme = normalizedScheme(url)
        return scheme.isEmpty ? "unknown" : scheme
    }

    private static func sameAuthority(_ lhs: URL,
                                      _ rhs: URL,
                                      defaultPortScheme: String) -> Bool {
        let lhsHost = lhs.host?.lowercased()
        let rhsHost = rhs.host?.lowercased()
        guard lhsHost == rhsHost else { return false }
        return effectivePort(lhs, defaultPortScheme: defaultPortScheme)
            == effectivePort(rhs, defaultPortScheme: defaultPortScheme)
    }

    private static func effectivePort(_ url: URL, defaultPortScheme: String) -> Int {
        if let port = url.port {
            return port
        }
        switch normalizedScheme(url).isEmpty ? defaultPortScheme : normalizedScheme(url) {
        case "http", "ws":
            return 80
        case "https", "wss":
            return 443
        default:
            return -1
        }
    }
}
