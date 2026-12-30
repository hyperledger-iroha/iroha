// Run from the repository root on macOS with swift scripts/swift/check_account_qr.swift.
// Exercise independent platform scanners against Rust account and payment symbols.

import CoreImage
import Foundation
import Vision

struct Fixtures: Decodable {
    let quietZoneModules: Int
    let symbols: [Symbol]
}

struct PaymentFixtures: Decodable {
    struct Request: Decodable {
        let name: String
        let digits: String
        let modules: [String]
    }
    let valid: [Request]
}

struct Symbol: Decodable {
    let caseId: String
    let sentinel: String
    let literal: String
    let width: Int
    let modules: [String]

    func raster(pixels: Int, quiet: Int) throws -> CGImage {
        guard (21...177).contains(width), modules.count == width else {
            throw ScanError.malformed(caseId)
        }
        let rows = try modules.map { row -> [UInt8] in
            guard row.utf8.count == (width + 7) / 8 * 2, row.count == row.utf8.count else {
                throw ScanError.malformed(caseId)
            }
            return try stride(from: 0, to: row.count, by: 2).map { offset in
                guard let pair = UInt8(row.dropFirst(offset).prefix(2), radix: 16) else {
                    throw ScanError.malformed(caseId)
                }
                return pair
            }
        }
        // Sample pixel centers. The SVG edges rarely coincide with integer screen pixels.
        let coordinates = (0..<pixels).map {
            ((2 * $0 + 1) * (width + 2 * quiet)) / (2 * pixels) - quiet
        }
        var gray = [UInt8](repeating: 255, count: pixels * pixels)
        for (py, y) in coordinates.enumerated() where (0..<width).contains(y) {
            for (px, x) in coordinates.enumerated() where (0..<width).contains(x) {
                if rows[y][x / 8] & (0x80 >> (x % 8)) != 0 {
                    gray[py * pixels + px] = 0
                }
            }
        }
        guard let data = CGDataProvider(data: Data(gray) as CFData),
              let image = CGImage(
                width: pixels, height: pixels, bitsPerComponent: 8, bitsPerPixel: 8,
                bytesPerRow: pixels, space: CGColorSpaceCreateDeviceGray(),
                bitmapInfo: CGBitmapInfo(rawValue: 0), provider: data, decode: nil,
                shouldInterpolate: false, intent: .defaultIntent
              ) else { throw ScanError.malformed(caseId) }
        return image
    }
}

enum ScanError: Error {
    case malformed(String)
    case unavailable
    case mismatch(String, String, String, Int)
}

let url = URL(fileURLWithPath: "fixtures/account/id_commitment_qr_vectors.json")
let decoder = JSONDecoder()
decoder.keyDecodingStrategy = .convertFromSnakeCase
let fixtures = try decoder.decode(Fixtures.self, from: Data(contentsOf: url))
guard fixtures.quietZoneModules == 4, fixtures.symbols.count == 50 else {
    throw ScanError.malformed(url.path)
}
let paymentURL = URL(fileURLWithPath: "fixtures/sdk/payment_qr_v1.json")
let payments = try decoder.decode(PaymentFixtures.self, from: Data(contentsOf: paymentURL))
guard !payments.valid.isEmpty else { throw ScanError.malformed(paymentURL.path) }
let symbols = fixtures.symbols + payments.valid.map {
    Symbol(caseId: $0.name, sentinel: "IPAY", literal: $0.digits,
           width: $0.modules.count, modules: $0.modules)
}
let context = CIContext(options: [.useSoftwareRenderer: true])
guard let scanner = CIDetector(
    ofType: CIDetectorTypeQRCode, context: context,
    options: [CIDetectorAccuracy: CIDetectorAccuracyHigh]
) else { throw ScanError.unavailable }

for size in [192, 384, 576] {
    for symbol in symbols {
        try autoreleasepool {
            let image = try symbol.raster(pixels: size, quiet: fixtures.quietZoneModules)
            let features = scanner.features(in: CIImage(cgImage: image)) as? [CIQRCodeFeature]
            guard features?.count == 1,
                  features?.first?.messageString?.utf8.elementsEqual(symbol.literal.utf8) == true else {
                throw ScanError.mismatch("Core Image", symbol.caseId, symbol.sentinel, size)
            }
            let request = VNDetectBarcodesRequest()
            request.symbologies = [.qr]
            try VNImageRequestHandler(cgImage: image).perform([request])
            guard request.results?.count == 1,
                  request.results?.first?.payloadStringValue?.utf8.elementsEqual(symbol.literal.utf8) == true else {
                throw ScanError.mismatch("Vision", symbol.caseId, symbol.sentinel, size)
            }
        }
    }
    print("Core Image and Vision each decoded \(symbols.count) exact QR payloads at \(size) px.")
}
