import Foundation
import CryptoKit
import XCTest
@testable import InfoDietListen

final class PairingConformanceTests: XCTestCase {
  private struct Fixture: Decodable {
    let now: Int64
    let app: String
    let vectors: [Vector]
    let fingerprints: [FingerprintVector]
  }
  private struct Vector: Decodable {
    let name: String
    let kind: String
    let json: String
    let valid: Bool
  }
  private struct FingerprintVector: Decodable {
    let rawHex: String
    let fingerprint: String
  }
  // Embedded from the exact same vectors.json consumed by the TypeScript lane. No test-bundle resource setup.
  private let fixtureJSON = "__FIXTURE__"

  func testSharedVectorsAndRoundTrips() throws {
    let fixture = try JSONDecoder().decode(Fixture.self, from: Data(fixtureJSON.utf8))
    for vector in fixture.vectors {
      let data = Data(vector.json.utf8)
      do {
        let encoded: Data
        switch vector.kind {
        case "Invitation":
          let parsed = try InvitationParser.parse(data, expectedApp: fixture.app, now: fixture.now)
          encoded = try JSONEncoder().encode(parsed.invitation)
        case "Redeem": encoded = try JSONEncoder().encode(JSONDecoder().decode(Redeem.self, from: data))
        case "Redeemed": encoded = try JSONEncoder().encode(JSONDecoder().decode(Redeemed.self, from: data))
        default: XCTFail("Unknown fixture: \(vector.kind)"); continue
        }
        XCTAssertTrue(vector.valid, "Unexpected acceptance: \(vector.name)")
        let before = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? NSDictionary)
        let after = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? NSDictionary)
        XCTAssertEqual(before, after, "Roundtrip: \(vector.name)")
      } catch {
        XCTAssertFalse(vector.valid, "Unexpected rejection: \(vector.name): \(error)")
      }
    }
  }

  func testNormativeRawPublicKeyFingerprint() throws {
    let fixture = try JSONDecoder().decode(Fixture.self, from: Data(fixtureJSON.utf8))
    for vector in fixture.fingerprints {
      let characters = Array(vector.rawHex)
      let bytes = try stride(from: 0, to: characters.count, by: 2).map { index in
        try XCTUnwrap(UInt8(String(characters[index...index + 1]), radix: 16))
      }
      XCTAssertEqual(bytes.count, 32)
      let digest = Data(SHA256.hash(data: Data(bytes)))
      let actual = "sha256:" + digest.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
      XCTAssertEqual(actual, vector.fingerprint)
    }
  }
}
