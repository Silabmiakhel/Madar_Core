// Historical test excerpt; inactive until replacement transport is implemented.
// Original fixture: kernel/evidence/live_snapshot.rs governed_cycle_contract.
        // Exercise the actual HTTP dispatcher with the same serialized global fixture.
        let secret = "test-only-deputy-token-01234567890123456789";
        let headers = format!("POST /deputy/evidence-cycle HTTP/1.1\r\nAuthorization: Bearer {}\r\n", secret);
        let payload = format!(r#"{{"expected_generation":{},"limit":3,"names":["book:a","book:b","book:c"],"relations":[["book:a","book:b"]],"roots":[0],"approval":{{"teacher_authorized":true,"kb_evidence_verified":true,"validation_approved":true,"experiment_approved":true}}}}"#, before.1 + 1);
        let dispatch = |h: &str, local: bool, body: &[u8]| crate::http::deputy_route(
            "POST", "/deputy/evidence-cycle", body, h, local, secret).unwrap();
        assert_eq!(dispatch("", true, payload.as_bytes()).0, "403 Forbidden");
        assert_eq!(dispatch(&headers, false, payload.as_bytes()).0, "403 Forbidden");
        assert_eq!(dispatch(&headers, true, b"{}").0, "403 Forbidden");
        assert_eq!(status().1, before.1 + 1);
        let response = dispatch(&headers, true, payload.as_bytes());
        assert_eq!(response.0, "200 OK");
        let report = crate::json::Json::parse(&response.2).unwrap();
        assert_eq!(report.get_bool("policy_applied"), Some(false));
        let settings = crate::http::deputy_route("GET", "/deputy/settings", &[], "", true, "").unwrap();
        let json = crate::json::Json::parse(&settings.2).unwrap();
        assert_eq!(json.get("evidence_cycles").unwrap().get_u64("completed"), Some(2));
        assert_eq!(versioned_policy_snapshot().0, policy);
