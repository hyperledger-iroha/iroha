import Foundation

enum HexEncoding {
    private static let lowercase = Array("0123456789abcdef".utf8)
    private static let uppercase = Array("0123456789ABCDEF".utf8)

    static func encode(_ bytes: some ContiguousBytes, uppercase: Bool = false) -> String {
        let digits = uppercase ? Self.uppercase : Self.lowercase
        return bytes.withUnsafeBytes { input in
            // Each input byte initializes exactly two ASCII bytes in the final string.
            String(unsafeUninitializedCapacity: input.count * 2) { output in
                for (index, byte) in input.enumerated() {
                    output[2 * index] = digits[Int(byte >> 4)]
                    output[2 * index + 1] = digits[Int(byte & 0x0f)]
                }
                return input.count * 2
            }
        }
    }
}

extension Data {
    public init?(hexString: String) {
        let len = hexString.count
        if len % 2 != 0 { return nil }
        var data = Data(capacity: len / 2)
        var idx = hexString.startIndex
        while idx < hexString.endIndex {
            let next = hexString.index(idx, offsetBy: 2)
            let byteStr = hexString[idx..<next]
            guard let b = UInt8(byteStr, radix: 16) else { return nil }
            data.append(b)
            idx = next
        }
        self = data
    }

    func hexEncodedString() -> String {
        HexEncoding.encode(self)
    }
}
