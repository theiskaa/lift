import Foundation
import CryptoKit
func base64url(_ value: Data) -> String {
    value.base64EncodedString().replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
}
let env = ProcessInfo.processInfo.environment
let issued = Int(Date().timeIntervalSince1970)
let header = try JSONSerialization.data(withJSONObject: ["alg": "ES256", "typ": "JWT", "kid": env["LIFT_ASC_KEY_ID"]!])
let payload = try JSONSerialization.data(withJSONObject: ["iss": env["LIFT_ASC_ISSUER_ID"]!, "iat": issued, "exp": issued + 600, "aud": "appstoreconnect-v1"])
let message = base64url(header) + "." + base64url(payload)
let pem = try String(contentsOfFile: env["LIFT_ASC_KEY_PATH"]!, encoding: .utf8)
let key = try P256.Signing.PrivateKey(pemRepresentation: pem)
let signature = try key.signature(for: Data(message.utf8))
print(message + "." + base64url(signature.rawRepresentation))
