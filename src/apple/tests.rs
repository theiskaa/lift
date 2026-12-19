use super::*;
use serde_json::json;
use std::cell::Cell;

struct BuildApi {
    wrong_version: bool,
    calls: Cell<u32>,
}
impl Api for BuildApi {
    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        assert_eq!(method, "GET");
        assert!(body.is_none());
        self.calls.set(self.calls.get() + 1);
        if path.starts_with("/v1/apps?") {
            assert!(path.contains("filter[bundleId]=org.example.App"));
            return Ok(
                json!({"data":[{"type":"apps","id":"55","attributes":{"bundleId":"org.example.App"}}]}),
            );
        }
        assert!(path.contains("filter[preReleaseVersion.platform]=IOS"));
        assert!(path.contains("filter[version]=3&"));
        assert!(path.contains("filter[preReleaseVersion.version]=1.2.0&"));
        Ok(
            json!({"data":[{"type":"builds","id":"build-3","attributes":{"version":"3","processingState":"VALID","buildAudienceType":"APP_STORE_ELIGIBLE"},
            "relationships":{"preReleaseVersion":{"data":{"type":"preReleaseVersions","id":"v"}},"buildUpload":{"data":{"id":"upload-1"}},
            "buildBetaDetail":{"data":{"id":"beta"}}}}],"included":[{"type":"preReleaseVersions","id":"v","attributes":{"platform":"IOS","version":if self.wrong_version {"2.0"} else {"1.2.0"}}},
            {"id":"beta","type":"buildBetaDetails","attributes":{"internalBuildState":"IN_BETA_TESTING","externalBuildState":"READY_FOR_BETA_SUBMISSION"}}]}),
        )
    }
}

#[test]
fn looks_up_exact_ios_build_and_reports_separate_beta_states() {
    let api = BuildApi {
        wrong_version: false,
        calls: Cell::new(0),
    };
    let remote = lookup(&api, "org.example.App", "1.2.0", "3")
        .unwrap()
        .unwrap();
    assert_eq!(remote.id, "build-3");
    assert_eq!(remote.upload_id.as_deref(), Some("upload-1"));
    assert_eq!(
        remote.external_build_state.as_deref(),
        Some("READY_FOR_BETA_SUBMISSION")
    );
    assert!(
        lookup(
            &BuildApi {
                wrong_version: true,
                calls: Cell::new(0)
            },
            "org.example.App",
            "1.2.0",
            "3"
        )
        .is_err()
    );
}
