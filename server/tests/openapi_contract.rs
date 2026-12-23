use std::collections::BTreeSet;

use homework_server::dto::{
    Code, DiagnosticCause, DiagnosticInvariant, DiagnosticStage, ErrorDetail, ErrorDiagnostic,
    ErrorResponse, Id,
};
use serde_json::{json, Value};

const OPERATIONS: &[(&str, &str, &str, &str, bool)] = &[
    ("/api/v1/health", "get", "getHealth", "live", false),
    ("/api/v1/openapi.json", "get", "getOpenApiDocument", "live", false),
    ("/api/v1/auth/login", "post", "login", "live", false),
    ("/api/v1/auth/logout", "post", "logout", "live", true),
    ("/api/v1/auth/me", "get", "getCurrentUser", "live", true),
    ("/api/v1/auth/password", "post", "changePassword", "live", true),
    ("/api/v1/users", "post", "createUser", "live", true),
    ("/api/v1/users", "get", "listUsers", "live", true),
    ("/api/v1/users/{user_id}", "get", "getUser", "live", true),
    ("/api/v1/users/{user_id}", "patch", "updateUser", "live", true),
    ("/api/v1/users/{user_id}", "delete", "deleteUser", "live", true),
    (
        "/api/v1/users/{user_id}/reset-password",
        "post",
        "resetPassword",
        "live",
        true,
    ),
    ("/api/v1/runs", "post", "createRun", "contract-only", true),
    ("/api/v1/runs/{run_id}", "get", "getRun", "contract-only", true),
    (
        "/api/v1/runs/{run_id}/coverage",
        "get",
        "getRunCoverage",
        "contract-only",
        true,
    ),
    (
        "/api/v1/runs/{run_id}/pairs",
        "get",
        "listRunPairs",
        "contract-only",
        true,
    ),
    (
        "/api/v1/runs/{run_id}/pairs/{pair_id}",
        "get",
        "getRunPair",
        "contract-only",
        true,
    ),
    (
        "/api/v1/runs/{run_id}/pairs/{pair_id}/reviews",
        "post",
        "createPairReview",
        "contract-only",
        true,
    ),
];

const REQUIRED_SCHEMAS: &[&str] = &[
    "Id",
    "Sha256",
    "Unit",
    "Timestamp",
    "Code",
    "SafePath",
    "Mode",
    "PairStatus",
    "View",
    "UncertaintyInterval",
    "UncertaintyBand",
    "RiskUncertainty",
    "Disposition",
    "ReasonCode",
    "ExclusionReason",
    "EvidenceAnnotation",
    "AnalysisContextProvenance",
    "LoadedArtifact",
    "ReplayProvenance",
    "HealthResponse",
    "OpenApiDocument",
    "ErrorResponse",
    "ErrorDiagnostic",
    "DiagnosticStage",
    "DiagnosticCause",
    "DiagnosticInvariant",
    "ScalarMap",
    "SubmissionFile",
    "SubmissionInput",
    "CandidateIndexSpec",
    "CandidatePolicy",
    "SharedSource",
    "RunManifest",
    "SharedSourceSummary",
    "ManifestSummary",
    "RunCreateRequest",
    "RunAccepted",
    "ExclusionEntry",
    "ExclusionLedger",
    "CoverageBreakdown",
    "CoverageInclusion",
    "CandidateRecall",
    "CoverageLedger",
    "VersionManifest",
    "SupportScope",
    "RiskAssessment",
    "CalibratedRiskAssessment",
    "UncalibratedRiskAssessment",
    "RawSimilarity",
    "CohortRelative",
    "AlternativeExplanation",
    "EvidenceSpan",
    "EvidenceMatch",
    "VerifiedEvidenceSpan",
    "VerifiedEvidenceMatch",
    "PairReviewRequest",
    "PairReview",
    "PairRecord",
    "PairDetail",
    "PairPage",
    "RunDetail",
    "User",
    "LoginRequest",
    "LoginResponse",
    "ChangePasswordRequest",
    "UserCreateRequest",
    "UserUpdateRequest",
    "UserListResponse",
    "ResetPasswordRequest",
];

const HELPER_SCHEMAS: &[&str] = &[
    "Role",
    "ErrorDetail",
    "FieldError",
    "Limit",
    "NonEmptyString",
    "TrueValue",
    "MediaType",
    "SharedSourceProvenance",
    "CandidateSignal",
    "ExclusionOwnerKind",
    "EvidenceSide",
    "EvidenceProvenance",
    "LocationStatus",
    "EvidenceAnnotationKind",
    "ExplanationFlag",
    "BaselineKind",
    "CopyingPositiveTarget",
    "CalibratedStatus",
    "UncalibratedStatus",
    "ReviewStatus",
    "RunState",
    "RunAcceptedStatus",
    "PairOrderingBy",
    "PairOrderingTieBreaker",
    "PairPageOrdering",
    "CoverageInclusionEndpoint",
    "CoverageEnumerationStatus",
    "CoverageEnumerationQuery",
    "CoverageEnumeration",
    "CandidateRecallStatus",
    "LoadedArtifactRole",
];

const REMOVED_SCHEMAS: &[&str] = &[
    "ComparisonScope",
    "RegistryScope",
    "PermittedCollaboration",
    "EncoderVersion",
    "TokenizerVersion",
    "NormalizationVersion",
    "ChunkingVersion",
    "CalibrationVersion",
    "ThresholdVersion",
    "RuntimeEnvironment",
    "FullyExplainedRiskAssessment",
    "FullyExplainedStatus",
    "FullyExplainedPriorityBand",
    "RiskPriorityBand",
    "BoilerplateAnnotation",
    "NullValue",
    "Cursor",
];

const DIAGNOSTIC_STAGES: &[&str] = &[
    "configuration",
    "queue",
    "persistence",
    "execution",
    "core_execution",
    "core_output_validation",
    "response_projection",
    "server",
];

const DIAGNOSTIC_CAUSES: &[&str] = &[
    "invalid_configuration",
    "storage_unavailable",
    "storage_corrupt",
    "transaction_failed",
    "queue_io_failed",
    "worker_interrupted",
    "core_execution_failed",
    "core_output_invariant_failed",
    "serialization_failed",
    "evidence_verification_failed",
    "unexpected_failure",
];

const DIAGNOSTIC_INVARIANTS: &[&str] = &[
    "pair_identity",
    "pair_orientation",
    "duplicate_pair",
    "raw_similarity_invalid",
    "cohort_relative_invalid",
    "risk_variant_invalid",
    "fully_explained_invalid",
    "evidence_span_bounds",
    "evidence_span_invalid",
    "evidence_hash_mismatch",
    "evidence_length_mismatch",
    "evidence_location_invalid",
    "evidence_uniqueness",
    "evidence_match_invalid",
    "coverage_mismatch",
    "manifest_summary_invalid",
    "exclusion_invalid",
    "version_incomplete",
    "ordering_invalid",
    "model_output_invalid",
    "payload_invariant_invalid",
];

fn document() -> Value {
    serde_json::from_str(&homework_server::openapi_json())
        .expect("generated OpenAPI document must be valid JSON")
}

fn is_chinese(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

fn assert_chinese(label: &str, value: Option<&str>) {
    let text = value.unwrap_or_else(|| panic!("{label} must be present"));
    assert!(is_chinese(text), "{label} must be Simplified Chinese: {text}");
}

fn schema<'a>(doc: &'a Value, name: &str) -> &'a Value {
    doc.get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(|schemas| schemas.get(name))
        .unwrap_or_else(|| panic!("missing component schema {name}"))
}

fn resolve<'a>(doc: &'a Value, mut node: &'a Value) -> &'a Value {
    for _ in 0..32 {
        let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
            return node;
        };
        let pointer = reference
            .strip_prefix('#')
            .unwrap_or_else(|| panic!("$ref must be internal: {reference}"));
        node = doc
            .pointer(pointer)
            .unwrap_or_else(|| panic!("unresolved $ref: {reference}"));
    }
    panic!("$ref chain is too deep");
}

fn collect_refs(node: &Value, out: &mut BTreeSet<String>) {
    match node {
        Value::Object(map) => {
            if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
                out.insert(reference.to_owned());
            }
            for (key, value) in map {
                if key == "$ref" {
                    continue;
                }
                collect_refs(value, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_refs(item, out);
            }
        }
        _ => {}
    }
}

fn raw_allows_null(node: &Value) -> bool {
    if node.get("nullable").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    match node.get("type") {
        Some(Value::String(kind)) => kind == "null",
        Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind.as_str() == Some("null")),
        _ => false,
    }
}

fn allows_null(doc: &Value, node: &Value) -> bool {
    if raw_allows_null(node) {
        return true;
    }
    let resolved = resolve(doc, node);
    if raw_allows_null(resolved) {
        return true;
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(branches) = resolved.get(key).and_then(Value::as_array) {
            if branches
                .iter()
                .any(|branch| raw_allows_null(branch) || allows_null(doc, branch))
            {
                return true;
            }
        }
    }
    false
}

fn schema_types(node: &Value) -> Vec<String> {
    match node.get("type") {
        Some(Value::String(kind)) => vec![kind.clone()],
        Some(Value::Array(kinds)) => kinds
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn has_type(doc: &Value, node: &Value, expected: &str) -> bool {
    let resolved = resolve(doc, node);
    if schema_types(resolved).iter().any(|kind| kind == expected) {
        return true;
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(branches) = resolved.get(key).and_then(Value::as_array) {
            if branches
                .iter()
                .any(|branch| has_type(doc, branch, expected))
            {
                return true;
            }
        }
    }
    false
}

fn collect_schema_types(doc: &Value, node: &Value, out: &mut BTreeSet<String>) {
    let resolved = resolve(doc, node);
    for kind in schema_types(resolved) {
        out.insert(kind);
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(branches) = resolved.get(key).and_then(Value::as_array) {
            for branch in branches {
                collect_schema_types(doc, branch, out);
            }
        }
    }
}

fn prop<'a>(node: &'a Value, field: &str) -> &'a Value {
    node.get("properties")
        .and_then(|properties| properties.get(field))
        .unwrap_or_else(|| panic!("missing property {field} in {node}"))
}

fn assert_closed_object_node(
    doc: &Value,
    label: &str,
    node: &Value,
    required: &[&str],
    required_nullable: &[&str],
    optional: &[&str],
    optional_nullable: &[&str],
) {
    let resolved = resolve(doc, node);
    assert!(
        has_type(doc, resolved, "object"),
        "{label} must be an object schema: {resolved}"
    );
    assert_eq!(
        resolved.get("additionalProperties"),
        Some(&Value::Bool(false)),
        "{label} must reject unknown properties"
    );
    let properties = resolved
        .get("properties")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("{label} is missing properties"));
    let mut expected_properties = BTreeSet::new();
    for field in required
        .iter()
        .chain(required_nullable)
        .chain(optional)
        .chain(optional_nullable)
    {
        expected_properties.insert((*field).to_owned());
    }
    let actual_properties: BTreeSet<String> = properties.keys().cloned().collect();
    assert_eq!(
        actual_properties, expected_properties,
        "{label} property set mismatch"
    );

    let required_list = resolved
        .get("required")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .expect("required entries must be strings")
                        .to_owned()
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let required_set: BTreeSet<String> = required_list.iter().cloned().collect();
    assert_eq!(
        required_set.len(),
        required_list.len(),
        "{label} has duplicate required entries"
    );
    let mut expected_required = BTreeSet::new();
    for field in required.iter().chain(required_nullable) {
        expected_required.insert((*field).to_owned());
    }
    assert_eq!(required_set, expected_required, "{label} required mismatch");

    for field in required {
        assert!(
            !allows_null(doc, prop(resolved, *field)),
            "{label}.{field} must not allow null"
        );
    }
    for field in required_nullable {
        assert!(
            allows_null(doc, prop(resolved, *field)),
            "{label}.{field} must remain required and allow null"
        );
    }
    for field in optional {
        assert!(
            !allows_null(doc, prop(resolved, *field)),
            "{label}.{field} is optional non-null and must not allow null"
        );
    }
    for field in optional_nullable {
        assert!(
            allows_null(doc, prop(resolved, *field)),
            "{label}.{field} is optional nullable and must allow null"
        );
    }
}

fn assert_closed_object(
    doc: &Value,
    name: &str,
    required: &[&str],
    required_nullable: &[&str],
    optional: &[&str],
    optional_nullable: &[&str],
) {
    assert_closed_object_node(
        doc,
        name,
        schema(doc, name),
        required,
        required_nullable,
        optional,
        optional_nullable,
    );
}

fn assert_type(doc: &Value, label: &str, node: &Value, kind: &str) {
    assert!(
        has_type(doc, node, kind),
        "{label} must have schema type {kind}: {node}"
    );
}

fn assert_refs(node: &Value, label: &str, expected: &[&str]) {
    let mut refs = BTreeSet::new();
    collect_refs(node, &mut refs);
    let expected: BTreeSet<String> = expected
        .iter()
        .map(|name| format!("#/components/schemas/{name}"))
        .collect();
    assert_eq!(refs, expected, "{label} references mismatch: {node}");
}

fn collect_enum_strings(doc: &Value, node: &Value, out: &mut BTreeSet<String>) -> bool {
    let resolved = resolve(doc, node);
    if let Some(values) = resolved.get("enum").and_then(Value::as_array) {
        let mut found = false;
        for value in values {
            match value.as_str() {
                Some(text) => {
                    out.insert(text.to_owned());
                    found = true;
                }
                None => return false,
            }
        }
        return found;
    }
    for key in ["oneOf", "anyOf", "allOf"] {
        if let Some(branches) = resolved.get(key).and_then(Value::as_array) {
            for branch in branches {
                let branch_types = schema_types(resolve(doc, branch));
                if !branch_types.is_empty() && branch_types.iter().all(|kind| kind == "null") {
                    continue;
                }
                if collect_enum_strings(doc, branch, out) {
                    return true;
                }
            }
        }
    }
    false
}

fn assert_enum_values(doc: &Value, label: &str, node: &Value, expected: &[&str]) {
    let resolved = resolve(doc, node);
    assert!(
        has_type(doc, node, "string"),
        "{label} must be a string enum: {resolved}"
    );
    let mut actual = BTreeSet::new();
    assert!(
        collect_enum_strings(doc, node, &mut actual),
        "{label} is missing enum values: {resolved}"
    );
    let expected: BTreeSet<String> = expected.iter().map(|value| (*value).to_owned()).collect();
    assert_eq!(actual, expected, "{label} enum values mismatch");
}

fn array_items_node<'a>(doc: &'a Value, label: &str, node: &'a Value) -> &'a Value {
    assert!(
        has_type(doc, node, "array"),
        "{label} must be an array schema: {node}"
    );
    let resolved = resolve(doc, node);
    resolved
        .get("items")
        .or_else(|| {
            ["anyOf", "oneOf", "allOf"].iter().find_map(|key| {
                resolved
                    .get(*key)
                    .and_then(Value::as_array)
                    .and_then(|branches| {
                        branches
                            .iter()
                            .find_map(|branch| resolve(doc, branch).get("items"))
                    })
            })
        })
        .unwrap_or_else(|| panic!("{label} array is missing items: {resolved}"))
}

fn assert_array_items(doc: &Value, label: &str, node: &Value, expected_name: &str) {
    let items = array_items_node(doc, label, node);
    let mut refs = BTreeSet::new();
    collect_refs(items, &mut refs);
    let expected_ref = format!("#/components/schemas/{expected_name}");
    if refs.is_empty() {
        let Some(expected) = doc
            .get("components")
            .and_then(|components| components.get("schemas"))
            .and_then(|schemas| schemas.get(expected_name))
        else {
            panic!(
                "{label} inline items need a structural check because schema {expected_name} is not emitted"
            );
        };
        assert_eq!(
            resolve(doc, items),
            resolve(doc, expected),
            "{label} inline items must match schema {expected_name}"
        );
    } else {
        assert_eq!(
            refs,
            BTreeSet::from([expected_ref]),
            "{label} items must reference {expected_name}"
        );
    }
}

fn assert_array_items_string_enum(doc: &Value, label: &str, node: &Value, expected: &[&str]) {
    let items = array_items_node(doc, label, node);
    assert_enum_values(doc, &format!("{label} items"), items, expected);
}

fn assert_array_items_non_empty_string(doc: &Value, label: &str, node: &Value) {
    let items = array_items_node(doc, label, node);
    let resolved = resolve(doc, items);
    assert_type(doc, &format!("{label} items"), resolved, "string");
    let min = find_number_constraint(doc, resolved, "minLength").unwrap_or(0.0);
    assert!(
        min >= 1.0,
        "{label} items must require non-empty strings: {resolved}"
    );
}

fn assert_true_only(doc: &Value, label: &str, node: &Value) {
    let resolved = resolve(doc, node);
    assert!(
        has_type(doc, node, "boolean"),
        "{label} must be boolean: {resolved}"
    );
    assert_eq!(
        resolved.get("enum"),
        Some(&serde_json::json!([true])),
        "{label} must be the constant literal true: {resolved}"
    );
}

fn find_number_constraint(doc: &Value, node: &Value, key: &str) -> Option<f64> {
    let resolved = resolve(doc, node);
    if let Some(value) = resolved.get(key).and_then(Value::as_f64) {
        return Some(value);
    }
    for branch_key in ["oneOf", "anyOf", "allOf"] {
        if let Some(branches) = resolved.get(branch_key).and_then(Value::as_array) {
            for branch in branches {
                if let Some(value) = find_number_constraint(doc, branch, key) {
                    return Some(value);
                }
            }
        }
    }
    None
}

fn assert_string_bound(doc: &Value, label: &str, node: &Value, key: &str, expected: f64) {
    let actual = find_number_constraint(doc, node, key)
        .unwrap_or_else(|| panic!("{label} is missing {key}: {node}"));
    assert_eq!(actual, expected, "{label} {key} mismatch");
}

fn assert_min_items(doc: &Value, label: &str, node: &Value, expected: u64) {
    let resolved = resolve(doc, node);
    let actual = resolved
        .get("minItems")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("{label} is missing minItems: {resolved}"));
    assert_eq!(actual, expected, "{label} minItems mismatch");
}

fn parameter<'a>(op: &'a Value, name: &str) -> &'a Value {
    op.get("parameters")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("operation is missing parameters: {op}"))
        .iter()
        .find(|param| param.get("name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("operation is missing parameter {name}"))
}

fn assert_no_parameters(op: &Value) {
    match op.get("parameters") {
        None => {}
        Some(Value::Array(items)) => assert!(items.is_empty(), "expected no parameters: {op}"),
        Some(other) => panic!("parameters must be an array: {other}"),
    }
}

fn assert_parameter(
    op: &Value,
    name: &str,
    location: &str,
    required: bool,
    schema_ref: Option<&str>,
) {
    let param = parameter(op, name);
    assert_eq!(param.get("in").and_then(Value::as_str), Some(location));
    assert_eq!(
        param.get("required").and_then(Value::as_bool).unwrap_or(false),
        required
    );
    assert_chinese(
        &format!("parameter {name} description"),
        param.get("description").and_then(Value::as_str),
    );
    let schema = param
        .get("schema")
        .unwrap_or_else(|| panic!("parameter {name} is missing schema"));
    if let Some(expected) = schema_ref {
        assert_refs(schema, &format!("parameter {name} schema"), &[expected]);
    }
}

fn response<'a>(op: &'a Value, status: &str) -> &'a Value {
    op.get("responses")
        .and_then(|responses| responses.get(status))
        .unwrap_or_else(|| panic!("missing response {status}: {op}"))
}

fn response_schema<'a>(op: &'a Value, status: &str) -> &'a Value {
    let response = response(op, status);
    let content = response
        .get("content")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("response {status} is missing content"));
    assert_eq!(
        content.len(),
        1,
        "response {status} must use only application/json"
    );
    content
        .get("application/json")
        .and_then(|media| media.get("schema"))
        .unwrap_or_else(|| panic!("response {status} is missing application/json schema"))
}

fn assert_response_statuses(op: &Value, expected: &[&str]) {
    let actual: BTreeSet<String> = op
        .get("responses")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("operation missing responses"))
        .keys()
        .cloned()
        .collect();
    let expected: BTreeSet<String> = expected.iter().map(|status| (*status).to_owned()).collect();
    assert_eq!(actual, expected, "response status set mismatch");
}

fn assert_header_string(doc: &Value, op: &Value, status: &str, header: &str, label: &str) {
    let response = response(op, status);
    let header_value = response
        .get("headers")
        .and_then(|headers| headers.get(header))
        .unwrap_or_else(|| panic!("{label} response {status} is missing header {header}"));
    let schema = header_value
        .get("schema")
        .unwrap_or_else(|| panic!("{label} header {header} is missing schema"));
    let resolved = resolve(doc, schema);
    assert!(
        has_type(doc, resolved, "string"),
        "{label} header {header} must be a string: {resolved}"
    );
}

fn assert_response_schema_ref(op: &Value, status: &str, expected_schema: &str) {
    let schema = response_schema(op, status);
    assert_refs(
        schema,
        &format!("response {status} schema"),
        &[expected_schema],
    );
    let response = response(op, status);
    assert_chinese(
        &format!("response {status} description"),
        response.get("description").and_then(Value::as_str),
    );
}

fn assert_error_response(
    doc: &Value,
    op: &Value,
    status: &str,
    label: &str,
    require_www_authenticate: bool,
) {
    assert_response_schema_ref(op, status, "ErrorResponse");
    if require_www_authenticate {
        assert_header_string(doc, op, status, "WWW-Authenticate", label);
    }
}

fn assert_request_body(op: &Value, expected_schema: &str) {
    let body = op
        .get("requestBody")
        .unwrap_or_else(|| panic!("operation is missing requestBody"));
    assert_eq!(
        body.get("required").and_then(Value::as_bool),
        Some(true),
        "request body must be required"
    );
    let content = body
        .get("content")
        .and_then(Value::as_object)
        .expect("request body content");
    assert_eq!(
        content.len(),
        1,
        "request body must use only application/json"
    );
    let schema = content
        .get("application/json")
        .and_then(|media| media.get("schema"))
        .unwrap_or_else(|| panic!("request body is missing application/json schema"));
    assert_refs(schema, "request body schema", &[expected_schema]);
}

fn assert_no_request_body(op: &Value) {
    assert!(
        op.get("requestBody").is_none(),
        "operation must not declare a request body"
    );
}

fn assert_no_content_response(op: &Value, status: &str, label: &str) {
    let response = response(op, status);
    assert_chinese(
        &format!("{label} response {status} description"),
        response.get("description").and_then(Value::as_str),
    );
    match response.get("content") {
        None => {}
        Some(Value::Object(content)) => {
            assert!(
                content.is_empty(),
                "{label} response {status} must not declare a body"
            );
        }
        Some(other) => panic!("{label} response {status} content must be absent or empty: {other}"),
    }
}

fn operation<'a>(doc: &'a Value, path: &str, method: &str) -> &'a Value {
    doc.get("paths")
        .and_then(|paths| paths.get(path))
        .and_then(|item| item.get(method))
        .unwrap_or_else(|| panic!("missing operation {method} {path}"))
}

fn contains_property_key(node: &Value, field: &str) -> bool {
    match node {
        Value::Object(map) => {
            if map
                .get("properties")
                .and_then(Value::as_object)
                .map_or(false, |properties| properties.contains_key(field))
            {
                return true;
            }
            map.values().any(|value| contains_property_key(value, field))
        }
        Value::Array(items) => items.iter().any(|item| contains_property_key(item, field)),
        _ => false,
    }
}

fn assert_string_array(doc: &Value, label: &str, node: &Value) {
    let items = array_items_node(doc, label, node);
    assert_type(doc, &format!("{label} items"), items, "string");
}

fn reachable_component_schemas(doc: &Value, root: &str) -> BTreeSet<String> {
    let mut reachable = BTreeSet::new();
    let mut stack = vec![root.to_owned()];
    while let Some(name) = stack.pop() {
        if !reachable.insert(name.clone()) {
            continue;
        }
        let mut refs = BTreeSet::new();
        collect_refs(schema(doc, &name), &mut refs);
        for reference in refs {
            if let Some(target) = reference.strip_prefix("#/components/schemas/") {
                stack.push(target.to_owned());
            }
        }
    }
    reachable
}

const CONTENT_HASH_FIELDS: &[&str] = &[
    "excerpt_base64",
    "content_base64",
    "content_sha256",
    "excerpt_sha256",
];
const NO_VERIFIED_SCHEMAS: &[&str] = &[
    "VerifiedEvidenceSpan",
    "VerifiedEvidenceMatch",
    "PairDetail",
];
const LIST_FORBIDDEN_SCHEMAS: &[&str] = &[
    "EvidenceMatch",
    "EvidenceSpan",
    "VerifiedEvidenceSpan",
    "VerifiedEvidenceMatch",
    "PairDetail",
    "PairReview",
];

fn assert_no_properties_in_reachable(
    doc: &Value,
    root: &str,
    forbidden_fields: &[&str],
    forbidden_schemas: &[&str],
) {
    let reachable = reachable_component_schemas(doc, root);
    for name in &reachable {
        assert!(
            !forbidden_schemas.contains(&name.as_str()),
            "schema {root} must not reach {name}"
        );
        for field in forbidden_fields {
            assert!(
                !contains_property_key(schema(doc, name), field),
                "schema {root} reaches {name}.{field}, which violates the response boundary"
            );
        }
    }
}

#[test]
fn document_metadata_and_operation_inventory() {
    let doc = document();
    let version = doc
        .get("openapi")
        .and_then(Value::as_str)
        .expect("openapi version");
    assert!(
        version.starts_with("3.1.")
            && version.len() > 4
            && version[4..].chars().all(|c| c.is_ascii_digit()),
        "expected OpenAPI 3.1 document, got {version}"
    );

    let info = doc.get("info").expect("info");
    assert_chinese("info.title", info.get("title").and_then(Value::as_str));
    assert_chinese(
        "info.description",
        info.get("description").and_then(Value::as_str),
    );
    assert_eq!(
        info.get("version").and_then(Value::as_str),
        Some("0.3.0"),
        "contract version metadata must be 0.3.0"
    );

    if let Some(tags) = doc.get("tags").and_then(Value::as_array) {
        for tag in tags {
            if let Some(description) = tag.get("description").and_then(Value::as_str) {
                assert_chinese("tag description", Some(description));
            }
        }
    }

    let paths = doc
        .get("paths")
        .and_then(Value::as_object)
        .expect("paths must be an object");
    let expected_paths: BTreeSet<String> = OPERATIONS
        .iter()
        .map(|(path, ..)| (*path).to_owned())
        .collect();
    let actual_paths: BTreeSet<String> = paths.keys().cloned().collect();
    assert_eq!(actual_paths, expected_paths, "path inventory mismatch");

    let mut expected_methods: std::collections::BTreeMap<&str, BTreeSet<String>> =
        std::collections::BTreeMap::new();
    for &(path, method, ..) in OPERATIONS {
        expected_methods
            .entry(path)
            .or_default()
            .insert(method.to_owned());
    }
    for (path, item) in paths {
        let methods: BTreeSet<String> = item
            .as_object()
            .unwrap_or_else(|| panic!("path item for {path} must be an object"))
            .keys()
            .filter(|key| key.as_str() != "parameters")
            .cloned()
            .collect();
        assert_eq!(
            &methods, &expected_methods[path.as_str()],
            "path {path} method inventory mismatch"
        );
    }

    let mut seen_ids = BTreeSet::new();
    for &(path, method, operation_id, availability, authenticated) in OPERATIONS {
        let op = operation(&doc, path, method);
        assert!(seen_ids.insert(operation_id), "duplicate operationId");
        assert_eq!(
            op.get("operationId").and_then(Value::as_str),
            Some(operation_id)
        );
        assert_eq!(
            op.get("x-availability").and_then(Value::as_str),
            Some(availability),
            "availability mismatch for {operation_id}"
        );
        assert_chinese(
            &format!("{operation_id} description"),
            op.get("description").and_then(Value::as_str),
        );
        if let Some(summary) = op.get("summary").and_then(Value::as_str) {
            assert!(is_chinese(summary), "{operation_id} summary must be Chinese");
        }
        if authenticated {
            let security = op
                .get("security")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("{operation_id} must declare security"));
            assert_eq!(security.len(), 1);
            let requirement = security[0]
                .as_object()
                .expect("security requirement must be an object");
            assert_eq!(requirement.len(), 1);
            assert_eq!(
                requirement
                    .get("bearerAuth")
                    .and_then(Value::as_array)
                    .map(Vec::len),
                Some(0),
                "{operation_id} must require bearerAuth"
            );
        } else {
            match op.get("security") {
                None => {}
                Some(Value::Array(items)) => {
                    assert!(items.is_empty(), "{operation_id} must be public")
                }
                Some(other) => panic!("{operation_id} has invalid security: {other}"),
            }
        }
    }

    let live_count = OPERATIONS
        .iter()
        .filter(|(_, _, _, availability, _)| *availability == "live")
        .count();
    let contract_only_count = OPERATIONS
        .iter()
        .filter(|(_, _, _, availability, _)| *availability == "contract-only")
        .count();
    assert_eq!(OPERATIONS.len(), 18);
    assert_eq!((live_count, contract_only_count), (12, 6));
}

#[test]
fn operations_declare_exact_requests_responses_and_statuses() {
    let doc = document();

    let health = operation(&doc, "/api/v1/health", "get");
    assert_no_parameters(health);
    assert_no_request_body(health);
    assert_response_statuses(health, &["200"]);
    assert_response_schema_ref(health, "200", "HealthResponse");

    let openapi = operation(&doc, "/api/v1/openapi.json", "get");
    assert_no_parameters(openapi);
    assert_no_request_body(openapi);
    assert_response_statuses(openapi, &["200"]);
    assert_response_schema_ref(openapi, "200", "OpenApiDocument");

    let login = operation(&doc, "/api/v1/auth/login", "post");
    assert_no_parameters(login);
    assert_request_body(login, "LoginRequest");
    assert_response_statuses(login, &["200", "400", "401", "413", "422", "500"]);
    assert_response_schema_ref(login, "200", "LoginResponse");
    for status in ["400", "401", "413", "422", "500"] {
        assert_error_response(&doc, login, status, "login", false);
    }

    let logout = operation(&doc, "/api/v1/auth/logout", "post");
    assert_no_parameters(logout);
    assert_no_request_body(logout);
    assert_response_statuses(logout, &["204", "401", "500"]);
    assert_no_content_response(logout, "204", "logout");
    for status in ["401", "500"] {
        assert_error_response(&doc, logout, status, "logout", status == "401");
    }

    let current_user = operation(&doc, "/api/v1/auth/me", "get");
    assert_no_parameters(current_user);
    assert_no_request_body(current_user);
    assert_response_statuses(current_user, &["200", "401", "500"]);
    assert_response_schema_ref(current_user, "200", "User");
    for status in ["401", "500"] {
        assert_error_response(
            &doc,
            current_user,
            status,
            "getCurrentUser",
            status == "401",
        );
    }

    let change_password = operation(&doc, "/api/v1/auth/password", "post");
    assert_no_parameters(change_password);
    assert_request_body(change_password, "ChangePasswordRequest");
    assert_response_statuses(
        change_password,
        &["204", "400", "401", "413", "422", "500"],
    );
    assert_no_content_response(change_password, "204", "changePassword");
    for status in ["400", "401", "413", "422", "500"] {
        assert_error_response(
            &doc,
            change_password,
            status,
            "changePassword",
            status == "401",
        );
    }

    let create_user = operation(&doc, "/api/v1/users", "post");
    assert_no_parameters(create_user);
    assert_request_body(create_user, "UserCreateRequest");
    assert_response_statuses(
        create_user,
        &["201", "400", "401", "403", "409", "413", "422", "500"],
    );
    assert_response_schema_ref(create_user, "201", "User");
    for status in ["400", "401", "403", "409", "413", "422", "500"] {
        assert_error_response(&doc, create_user, status, "createUser", status == "401");
    }

    let list_users = operation(&doc, "/api/v1/users", "get");
    assert_no_parameters(list_users);
    assert_no_request_body(list_users);
    assert_response_statuses(list_users, &["200", "401", "403", "500"]);
    assert_response_schema_ref(list_users, "200", "UserListResponse");
    for status in ["401", "403", "500"] {
        assert_error_response(&doc, list_users, status, "listUsers", status == "401");
    }

    let get_user = operation(&doc, "/api/v1/users/{user_id}", "get");
    assert_no_request_body(get_user);
    assert_parameter(get_user, "user_id", "path", true, Some("Id"));
    assert_eq!(
        get_user
            .get("parameters")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1),
        "getUser parameters"
    );
    assert_response_statuses(get_user, &["200", "401", "403", "404", "500"]);
    assert_response_schema_ref(get_user, "200", "User");
    for status in ["401", "403", "404", "500"] {
        assert_error_response(&doc, get_user, status, "getUser", status == "401");
    }

    let update_user = operation(&doc, "/api/v1/users/{user_id}", "patch");
    assert_parameter(update_user, "user_id", "path", true, Some("Id"));
    assert_eq!(
        update_user
            .get("parameters")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1),
        "updateUser parameters"
    );
    assert_request_body(update_user, "UserUpdateRequest");
    assert_response_statuses(
        update_user,
        &[
            "200", "400", "401", "403", "404", "409", "413", "422", "500",
        ],
    );
    assert_response_schema_ref(update_user, "200", "User");
    for status in ["400", "401", "403", "404", "409", "413", "422", "500"] {
        assert_error_response(&doc, update_user, status, "updateUser", status == "401");
    }

    let delete_user = operation(&doc, "/api/v1/users/{user_id}", "delete");
    assert_parameter(delete_user, "user_id", "path", true, Some("Id"));
    assert_eq!(
        delete_user
            .get("parameters")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1),
        "deleteUser parameters"
    );
    assert_no_request_body(delete_user);
    assert_response_statuses(
        delete_user,
        &["204", "401", "403", "404", "409", "500"],
    );
    assert_no_content_response(delete_user, "204", "deleteUser");
    for status in ["401", "403", "404", "409", "500"] {
        assert_error_response(&doc, delete_user, status, "deleteUser", status == "401");
    }

    let reset_password = operation(&doc, "/api/v1/users/{user_id}/reset-password", "post");
    assert_parameter(reset_password, "user_id", "path", true, Some("Id"));
    assert_eq!(
        reset_password
            .get("parameters")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1),
        "resetPassword parameters"
    );
    assert_request_body(reset_password, "ResetPasswordRequest");
    assert_response_statuses(
        reset_password,
        &["204", "400", "401", "403", "404", "413", "422", "500"],
    );
    assert_no_content_response(reset_password, "204", "resetPassword");
    for status in ["400", "401", "403", "404", "413", "422", "500"] {
        assert_error_response(
            &doc,
            reset_password,
            status,
            "resetPassword",
            status == "401",
        );
    }

    let create_run = operation(&doc, "/api/v1/runs", "post");
    assert_no_parameters(create_run);
    assert_request_body(create_run, "RunCreateRequest");
    assert_response_statuses(
        create_run,
        &["202", "400", "401", "409", "413", "422", "429", "500"],
    );
    assert_response_schema_ref(create_run, "202", "RunAccepted");
    assert_header_string(&doc, create_run, "202", "Location", "createRun");
    for status in ["400", "401", "409", "413", "422", "429", "500"] {
        assert_error_response(
            &doc,
            create_run,
            status,
            "createRun",
            status == "401",
        );
    }

    let get_run = operation(&doc, "/api/v1/runs/{run_id}", "get");
    assert_no_request_body(get_run);
    assert_parameter(get_run, "run_id", "path", true, Some("Id"));
    assert_eq!(
        get_run
            .get("parameters")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1),
        "getRun parameters"
    );
    assert_response_statuses(get_run, &["200", "401", "404", "422", "500"]);
    assert_response_schema_ref(get_run, "200", "RunDetail");
    for status in ["401", "404", "422", "500"] {
        assert_error_response(&doc, get_run, status, "getRun", status == "401");
    }

    let coverage = operation(&doc, "/api/v1/runs/{run_id}/coverage", "get");
    assert_no_request_body(coverage);
    assert_parameter(coverage, "run_id", "path", true, Some("Id"));
    assert_eq!(
        coverage
            .get("parameters")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    assert_response_statuses(coverage, &["200", "401", "404", "409", "422", "500"]);
    assert_response_schema_ref(coverage, "200", "CoverageLedger");
    for status in ["401", "404", "409", "422", "500"] {
        assert_error_response(&doc, coverage, status, "getRunCoverage", status == "401");
    }

    let pairs = operation(&doc, "/api/v1/runs/{run_id}/pairs", "get");
    assert_no_request_body(pairs);
    let pair_parameters = pairs
        .get("parameters")
        .and_then(Value::as_array)
        .expect("listRunPairs parameters");
    let pair_parameter_names: BTreeSet<&str> = pair_parameters
        .iter()
        .filter_map(|param| param.get("name").and_then(Value::as_str))
        .collect();
    assert_eq!(
        pair_parameter_names,
        BTreeSet::from(["run_id", "view", "status", "submission_id", "page", "limit"])
    );
    assert_parameter(pairs, "run_id", "path", true, Some("Id"));
    assert_parameter(pairs, "view", "query", false, Some("View"));
    assert_parameter(pairs, "status", "query", false, Some("PairStatus"));
    assert_parameter(pairs, "submission_id", "query", false, Some("Id"));
    assert_parameter(pairs, "page", "query", false, None);
    assert_parameter(pairs, "limit", "query", false, None);
    let page_schema = parameter(pairs, "page")
        .get("schema")
        .expect("page schema");
    assert_type(&doc, "page schema", page_schema, "integer");
    assert_string_bound(&doc, "page schema", page_schema, "minimum", 1.0);
    assert_eq!(
        resolve(&doc, page_schema)
            .get("default")
            .and_then(Value::as_f64),
        Some(1.0)
    );
    let limit_schema = parameter(pairs, "limit")
        .get("schema")
        .expect("limit schema");
    assert_type(&doc, "limit schema", limit_schema, "integer");
    assert_string_bound(&doc, "limit schema", limit_schema, "minimum", 1.0);
    assert_string_bound(&doc, "limit schema", limit_schema, "maximum", 200.0);
    assert_eq!(
        resolve(&doc, limit_schema)
            .get("default")
            .and_then(Value::as_f64),
        Some(50.0)
    );
    assert_response_statuses(pairs, &["200", "400", "401", "404", "409", "422", "500"]);
    assert_response_schema_ref(pairs, "200", "PairPage");
    for status in ["400", "401", "404", "409", "422", "500"] {
        assert_error_response(&doc, pairs, status, "listRunPairs", status == "401");
    }

    let pair = operation(&doc, "/api/v1/runs/{run_id}/pairs/{pair_id}", "get");
    assert_no_request_body(pair);
    assert_parameter(pair, "run_id", "path", true, Some("Id"));
    assert_parameter(pair, "pair_id", "path", true, Some("Id"));
    assert_eq!(
        pair.get("parameters").and_then(Value::as_array).map(Vec::len),
        Some(2)
    );
    assert_response_statuses(pair, &["200", "401", "404", "409", "422", "500"]);
    assert_response_schema_ref(pair, "200", "PairDetail");
    for status in ["401", "404", "409", "422", "500"] {
        assert_error_response(&doc, pair, status, "getRunPair", status == "401");
    }

    let review = operation(&doc, "/api/v1/runs/{run_id}/pairs/{pair_id}/reviews", "post");
    assert_parameter(review, "run_id", "path", true, Some("Id"));
    assert_parameter(review, "pair_id", "path", true, Some("Id"));
    assert_eq!(
        review
            .get("parameters")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2)
    );
    assert_request_body(review, "PairReviewRequest");
    assert_response_statuses(
        review,
        &["201", "400", "401", "404", "409", "413", "422", "500"],
    );
    assert_response_schema_ref(review, "201", "PairReview");
    for status in ["400", "401", "404", "409", "413", "422", "500"] {
        assert_error_response(
            &doc,
            review,
            status,
            "createPairReview",
            status == "401",
        );
    }
}

#[test]
fn component_security_scheme_and_schema_inventory() {
    let doc = document();

    let schemes = doc
        .get("components")
        .and_then(|components| components.get("securitySchemes"))
        .and_then(Value::as_object)
        .expect("components.securitySchemes");
    let scheme_names: BTreeSet<&str> = schemes.keys().map(String::as_str).collect();
    assert_eq!(scheme_names, BTreeSet::from(["bearerAuth"]));
    let bearer = schemes.get("bearerAuth").expect("bearerAuth");
    assert_eq!(bearer.get("type").and_then(Value::as_str), Some("http"));
    assert_eq!(bearer.get("scheme").and_then(Value::as_str), Some("bearer"));
    if let Some(description) = bearer.get("description").and_then(Value::as_str) {
        assert!(is_chinese(description), "bearerAuth description must be Chinese");
    }

    let schemas = doc
        .get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .expect("components.schemas");
    let actual: BTreeSet<&str> = schemas.keys().map(String::as_str).collect();
    for &required in REQUIRED_SCHEMAS {
        assert!(
            actual.contains(required),
            "missing required component schema {required}"
        );
    }
    let allowed: BTreeSet<&str> = REQUIRED_SCHEMAS
        .iter()
        .chain(HELPER_SCHEMAS)
        .copied()
        .collect();
    for &name in &actual {
        assert!(
            allowed.contains(name),
            "unexpected component schema outside the 0.3.0 contract: {name}"
        );
    }
    for removed in REMOVED_SCHEMAS {
        assert!(
            !actual.contains(removed),
            "superseded schema {removed} must not be emitted in 0.3.0"
        );
    }
}

#[test]
fn every_reference_is_internal_and_resolves() {
    let doc = document();
    let mut refs = BTreeSet::new();
    collect_refs(&doc, &mut refs);
    assert!(!refs.is_empty(), "document must use schema references");
    for reference in refs {
        assert!(
            reference.starts_with("#/components/schemas/"),
            "unexpected non-schema or external $ref: {reference}"
        );
        let pointer = reference
            .strip_prefix('#')
            .expect("internal $ref starts with #");
        assert!(
            doc.pointer(pointer).is_some(),
            "unresolved $ref: {reference}"
        );
    }
}

#[test]
fn shared_types_and_live_schemas_match_contract() {
    let doc = document();

    let id = resolve(&doc, schema(&doc, "Id"));
    assert_type(&doc, "Id", id, "string");
    assert_string_bound(&doc, "Id", id, "minLength", 1.0);

    let sha256 = resolve(&doc, schema(&doc, "Sha256"));
    assert_type(&doc, "Sha256", sha256, "string");
    assert_eq!(
        sha256.get("pattern").and_then(Value::as_str),
        Some("^[0-9a-f]{64}$")
    );

    let unit = resolve(&doc, schema(&doc, "Unit"));
    assert_type(&doc, "Unit", unit, "number");
    assert_string_bound(&doc, "Unit", unit, "minimum", 0.0);
    assert_string_bound(&doc, "Unit", unit, "maximum", 1.0);

    let timestamp = resolve(&doc, schema(&doc, "Timestamp"));
    assert_type(&doc, "Timestamp", timestamp, "string");
    assert_eq!(
        timestamp.get("format").and_then(Value::as_str),
        Some("date-time")
    );

    let code = resolve(&doc, schema(&doc, "Code"));
    assert_type(&doc, "Code", code, "string");
    assert_eq!(
        code.get("pattern").and_then(Value::as_str),
        Some("^[a-z][a-z0-9_]*$")
    );

    let safe_path = resolve(&doc, schema(&doc, "SafePath"));
    assert_type(&doc, "SafePath", safe_path, "string");
    let pattern = safe_path
        .get("pattern")
        .and_then(Value::as_str)
        .expect("SafePath pattern");
    assert!(pattern.starts_with("^(?!/)"), "SafePath pattern: {pattern}");
    assert!(
        pattern.contains("\\\\.\\\\.") || pattern.contains("\\.\\."),
        "SafePath pattern must reject traversal segments: {pattern}"
    );

    assert_enum_values(
        &doc,
        "Mode",
        schema(&doc, "Mode"),
        &["exhaustive", "candidate"],
    );
    assert_enum_values(
        &doc,
        "PairStatus",
        schema(&doc, "PairStatus"),
        &["evaluated", "partial", "not_evaluated"],
    );
    assert_enum_values(&doc, "View", schema(&doc, "View"), &["all", "review_queue"]);
    assert_enum_values(
        &doc,
        "Disposition",
        schema(&doc, "Disposition"),
        &[
            "copying_positive",
            "shared_source_negative",
            "permitted_collaboration_negative",
            "unrelated_negative",
            "uncertain",
        ],
    );
    assert_enum_values(
        &doc,
        "ReasonCode",
        schema(&doc, "ReasonCode"),
        &[
            "blocking",
            "budget",
            "invalid_content",
            "excluded_scope",
            "unsupported_media",
            "other",
        ],
    );
    assert_enum_values(
        &doc,
        "ExclusionReason",
        schema(&doc, "ExclusionReason"),
        &["invalid_content", "unsupported_media", "excluded_scope", "other"],
    );

    assert_closed_object(
        &doc,
        "UncertaintyInterval",
        &["lower", "upper", "level"],
        &[],
        &[],
        &[],
    );
    let interval = schema(&doc, "UncertaintyInterval");
    assert_refs(prop(interval, "lower"), "UncertaintyInterval.lower", &["Unit"]);
    assert_refs(prop(interval, "upper"), "UncertaintyInterval.upper", &["Unit"]);
    let level = prop(interval, "level");
    assert_type(&doc, "UncertaintyInterval.level", level, "number");
    assert_string_bound(
        &doc,
        "UncertaintyInterval.level",
        level,
        "exclusiveMinimum",
        0.0,
    );
    assert_string_bound(&doc, "UncertaintyInterval.level", level, "maximum", 1.0);

    assert_closed_object(&doc, "UncertaintyBand", &["label"], &[], &[], &[]);
    assert_refs(
        prop(schema(&doc, "UncertaintyBand"), "label"),
        "UncertaintyBand.label",
        &["Id"],
    );

    let risk_uncertainty = schema(&doc, "RiskUncertainty");
    assert!(
        risk_uncertainty.get("oneOf").is_some() || risk_uncertainty.get("anyOf").is_some(),
        "RiskUncertainty must be a union"
    );
    assert_refs(
        risk_uncertainty,
        "RiskUncertainty",
        &["UncertaintyInterval", "UncertaintyBand"],
    );

    let scalar_map = resolve(&doc, schema(&doc, "ScalarMap"));
    assert_type(&doc, "ScalarMap", scalar_map, "object");
    assert_ne!(
        scalar_map.get("additionalProperties"),
        Some(&Value::Bool(false)),
        "ScalarMap must be open"
    );
    let additional = scalar_map
        .get("additionalProperties")
        .expect("ScalarMap additionalProperties");
    let mut additional_types = BTreeSet::new();
    collect_schema_types(&doc, additional, &mut additional_types);
    assert_eq!(
        additional_types,
        BTreeSet::from([
            "string".to_owned(),
            "number".to_owned(),
            "integer".to_owned(),
            "boolean".to_owned()
        ]),
        "ScalarMap additionalProperties types"
    );

    let health = resolve(&doc, schema(&doc, "HealthResponse"));
    assert_closed_object(&doc, "HealthResponse", &["status"], &[], &[], &[]);
    assert_enum_values(&doc, "HealthResponse.status", prop(health, "status"), &["ok"]);

    let openapi_doc = resolve(&doc, schema(&doc, "OpenApiDocument"));
    assert!(
        has_type(&doc, openapi_doc, "object"),
        "OpenApiDocument must be an object"
    );
    assert_ne!(
        openapi_doc.get("additionalProperties"),
        Some(&Value::Bool(false)),
        "OpenApiDocument must allow additional top-level keys"
    );
    let required: BTreeSet<String> = openapi_doc
        .get("required")
        .and_then(Value::as_array)
        .expect("OpenApiDocument required")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    assert_eq!(
        required,
        BTreeSet::from([
            "openapi".to_owned(),
            "info".to_owned(),
            "paths".to_owned()
        ])
    );
    let openapi_version = prop(openapi_doc, "openapi");
    assert_type(&doc, "OpenApiDocument.openapi", openapi_version, "string");
    assert!(
        openapi_version
            .get("pattern")
            .and_then(Value::as_str)
            .map_or(false, |pattern| pattern.contains("3\\.1\\.")),
        "OpenApiDocument.openapi must constrain 3.1.x"
    );
    let info = resolve(&doc, prop(openapi_doc, "info"));
    assert_type(&doc, "OpenApiDocument.info", info, "object");
    assert_ne!(info.get("additionalProperties"), Some(&Value::Bool(false)));
    let info_required: BTreeSet<String> = info
        .get("required")
        .and_then(Value::as_array)
        .expect("info required")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    assert_eq!(
        info_required,
        BTreeSet::from(["title".to_owned(), "version".to_owned()])
    );
    let paths = resolve(&doc, prop(openapi_doc, "paths"));
    assert_type(&doc, "OpenApiDocument.paths", paths, "object");
    assert!(
        paths
            .get("additionalProperties")
            .map_or(false, |value| value.is_object()),
        "OpenApiDocument.paths must be an open map of path item schemas"
    );

    for &name in REQUIRED_SCHEMAS {
        if let Some(description) = schema(&doc, name).get("description").and_then(Value::as_str) {
            assert!(
                is_chinese(description),
                "schema {name} description must be Simplified Chinese: {description}"
            );
        }
    }
}

#[test]
fn error_envelope_is_redacted_and_closed() {
    let doc = document();
    let envelope = schema(&doc, "ErrorResponse");
    assert_closed_object(&doc, "ErrorResponse", &["error"], &[], &[], &[]);

    let error_node = prop(envelope, "error");
    assert_closed_object_node(
        &doc,
        "ErrorResponse.error",
        error_node,
        &["code", "message", "request_id"],
        &[],
        &["field_errors", "diagnostic"],
        &[],
    );
    let error = resolve(&doc, error_node);
    let diagnostic = prop(error, "diagnostic");
    assert_refs(diagnostic, "ErrorResponse.error.diagnostic", &["ErrorDiagnostic"]);
    assert!(
        !allows_null(&doc, diagnostic),
        "ErrorResponse.error.diagnostic is optional non-null and must not allow null"
    );
    assert_refs(prop(error, "code"), "ErrorResponse.error.code", &["Code"]);
    let message = prop(error, "message");
    assert_type(&doc, "ErrorResponse.error.message", message, "string");
    assert_string_bound(&doc, "ErrorResponse.error.message", message, "maxLength", 512.0);
    assert_refs(
        prop(error, "request_id"),
        "ErrorResponse.error.request_id",
        &["Id"],
    );
    let field_errors = prop(error, "field_errors");
    let field_error_items =
        array_items_node(&doc, "ErrorResponse.error.field_errors", field_errors);
    assert_closed_object_node(
        &doc,
        "FieldError",
        field_error_items,
        &["field", "code"],
        &[],
        &["message"],
        &[],
    );
    let field_error = resolve(&doc, field_error_items);
    assert_refs(prop(field_error, "field"), "FieldError.field", &["Id"]);
    assert_refs(prop(field_error, "code"), "FieldError.code", &["Code"]);
    let field_message = prop(field_error, "message");
    assert_type(&doc, "FieldError.message", field_message, "string");
    assert_string_bound(&doc, "FieldError.message", field_message, "maxLength", 256.0);

    let schemas = doc
        .get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .expect("components.schemas");
    let diagnostic_owners: BTreeSet<&str> = schemas
        .iter()
        .filter(|(_, node)| contains_property_key(node, "diagnostic"))
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        diagnostic_owners
            .iter()
            .all(|name| *name == "ErrorResponse" || *name == "ErrorDetail"),
        "only the error envelope may declare diagnostic: {diagnostic_owners:?}"
    );
    assert!(
        !diagnostic_owners.is_empty(),
        "ErrorResponse.error must declare optional diagnostic"
    );
}

#[test]
fn error_diagnostic_schema_matches_contract() {
    let doc = document();
    assert_closed_object(
        &doc,
        "ErrorDiagnostic",
        &["stage", "cause", "retryable"],
        &[],
        &["invariant", "run_id", "pair_id"],
        &[],
    );
    let diagnostic = schema(&doc, "ErrorDiagnostic");
    assert_refs(
        prop(diagnostic, "stage"),
        "ErrorDiagnostic.stage",
        &["DiagnosticStage"],
    );
    assert_refs(
        prop(diagnostic, "cause"),
        "ErrorDiagnostic.cause",
        &["DiagnosticCause"],
    );
    assert_refs(
        prop(diagnostic, "invariant"),
        "ErrorDiagnostic.invariant",
        &["DiagnosticInvariant"],
    );
    assert_enum_values(
        &doc,
        "ErrorDiagnostic.stage",
        prop(diagnostic, "stage"),
        DIAGNOSTIC_STAGES,
    );
    assert_enum_values(
        &doc,
        "ErrorDiagnostic.cause",
        prop(diagnostic, "cause"),
        DIAGNOSTIC_CAUSES,
    );
    assert_enum_values(
        &doc,
        "ErrorDiagnostic.invariant",
        prop(diagnostic, "invariant"),
        DIAGNOSTIC_INVARIANTS,
    );
    assert_type(
        &doc,
        "ErrorDiagnostic.retryable",
        prop(diagnostic, "retryable"),
        "boolean",
    );
    for field in ["run_id", "pair_id"] {
        let node = prop(diagnostic, field);
        assert_type(&doc, &format!("ErrorDiagnostic.{field}"), node, "string");
        assert!(
            !allows_null(&doc, node),
            "ErrorDiagnostic.{field} is optional non-null and must not allow null"
        );
    }
    for name in [
        "ErrorDiagnostic",
        "DiagnosticStage",
        "DiagnosticCause",
        "DiagnosticInvariant",
    ] {
        if let Some(description) = schema(&doc, name).get("description").and_then(Value::as_str) {
            assert!(
                is_chinese(description),
                "schema {name} description must be Simplified Chinese: {description}"
            );
        }
    }
    for field in ["stage", "cause", "invariant", "retryable", "run_id", "pair_id"] {
        if let Some(description) = prop(diagnostic, field)
            .get("description")
            .and_then(Value::as_str)
        {
            assert!(
                is_chinese(description),
                "ErrorDiagnostic.{field} description must be Simplified Chinese: {description}"
            );
        }
    }
}

#[test]
fn error_diagnostic_constructor_derives_exact_mapping_rows() {
    let rows: &[(&str, &str, DiagnosticCause, DiagnosticStage, bool, &str, bool)] = &[
        (
            "configuration",
            "invalid_configuration",
            DiagnosticCause::InvalidConfiguration,
            DiagnosticStage::Configuration,
            false,
            "internal_error",
            false,
        ),
        (
            "persistence",
            "storage_unavailable",
            DiagnosticCause::StorageUnavailable,
            DiagnosticStage::Persistence,
            true,
            "internal_error",
            false,
        ),
        (
            "persistence",
            "storage_corrupt",
            DiagnosticCause::StorageCorrupt,
            DiagnosticStage::Persistence,
            false,
            "internal_error",
            false,
        ),
        (
            "persistence",
            "transaction_failed",
            DiagnosticCause::TransactionFailed,
            DiagnosticStage::Persistence,
            true,
            "internal_error",
            false,
        ),
        (
            "queue",
            "queue_io_failed",
            DiagnosticCause::QueueIoFailed,
            DiagnosticStage::Queue,
            true,
            "internal_error",
            false,
        ),
        (
            "execution",
            "worker_interrupted",
            DiagnosticCause::WorkerInterrupted,
            DiagnosticStage::Execution,
            false,
            "internal_error",
            false,
        ),
        (
            "core_execution",
            "core_execution_failed",
            DiagnosticCause::CoreExecutionFailed,
            DiagnosticStage::CoreExecution,
            false,
            "internal_error",
            false,
        ),
        (
            "core_output_validation",
            "core_output_invariant_failed",
            DiagnosticCause::CoreOutputInvariantFailed,
            DiagnosticStage::CoreOutputValidation,
            false,
            "core_output_invalid",
            true,
        ),
        (
            "response_projection",
            "evidence_verification_failed",
            DiagnosticCause::EvidenceVerificationFailed,
            DiagnosticStage::ResponseProjection,
            false,
            "internal_error",
            false,
        ),
        (
            "response_projection",
            "serialization_failed",
            DiagnosticCause::SerializationFailed,
            DiagnosticStage::ResponseProjection,
            false,
            "internal_error",
            false,
        ),
        (
            "server",
            "unexpected_failure",
            DiagnosticCause::UnexpectedFailure,
            DiagnosticStage::Server,
            false,
            "internal_error",
            false,
        ),
    ];
    assert_eq!(rows.len(), DIAGNOSTIC_CAUSES.len());

    let mut stages_seen = BTreeSet::new();
    let mut causes_seen = BTreeSet::new();
    for &(stage_text, cause_text, cause, stage, retryable, code, requires_invariant) in rows {
        let diagnostic = ErrorDiagnostic::new(
            cause,
            Some(DiagnosticInvariant::PairIdentity),
            Some("run-1".to_owned()),
            Some("pair-1".to_owned()),
        );
        assert_eq!(diagnostic.stage, stage, "{cause_text}");
        assert_eq!(diagnostic.stage.as_str(), stage_text, "{cause_text}");
        assert_eq!(diagnostic.cause, cause, "{cause_text}");
        assert_eq!(diagnostic.cause.as_str(), cause_text, "{cause_text}");
        assert_eq!(diagnostic.retryable, retryable, "{cause_text}");
        assert_eq!(diagnostic.code(), code, "{cause_text}");
        assert_eq!(diagnostic.run_id.as_deref(), Some("run-1"));
        assert_eq!(diagnostic.pair_id.as_deref(), Some("pair-1"));
        if requires_invariant {
            assert_eq!(diagnostic.invariant, Some(DiagnosticInvariant::PairIdentity));
        } else {
            assert_eq!(
                diagnostic.invariant, None,
                "{cause_text} must omit invariant"
            );
        }
        assert_eq!(stage_text.parse::<DiagnosticStage>(), Ok(stage));
        assert_eq!(cause_text.parse::<DiagnosticCause>(), Ok(cause));
        stages_seen.insert(stage_text);
        causes_seen.insert(cause_text);
    }
    assert_eq!(
        stages_seen,
        DIAGNOSTIC_STAGES.iter().copied().collect::<BTreeSet<_>>()
    );
    assert_eq!(
        causes_seen,
        DIAGNOSTIC_CAUSES.iter().copied().collect::<BTreeSet<_>>()
    );
    for invalid in [
        "",
        "Configuration",
        "unknown",
        "pair identity",
        "core-output-validation",
    ] {
        assert!(
            invalid.parse::<DiagnosticStage>().is_err(),
            "unexpected stage parse: {invalid:?}"
        );
    }
    for invalid in [
        "",
        "InvalidConfiguration",
        "unknown",
        "core-output-invariant-failed",
    ] {
        assert!(
            invalid.parse::<DiagnosticCause>().is_err(),
            "unexpected cause parse: {invalid:?}"
        );
    }
}

#[test]
fn error_diagnostic_allowlists_and_serialization_are_closed() {
    let invariants = [
        DiagnosticInvariant::PairIdentity,
        DiagnosticInvariant::PairOrientation,
        DiagnosticInvariant::DuplicatePair,
        DiagnosticInvariant::RawSimilarityInvalid,
        DiagnosticInvariant::CohortRelativeInvalid,
        DiagnosticInvariant::RiskVariantInvalid,
        DiagnosticInvariant::FullyExplainedInvalid,
        DiagnosticInvariant::EvidenceSpanBounds,
        DiagnosticInvariant::EvidenceSpanInvalid,
        DiagnosticInvariant::EvidenceHashMismatch,
        DiagnosticInvariant::EvidenceLengthMismatch,
        DiagnosticInvariant::EvidenceLocationInvalid,
        DiagnosticInvariant::EvidenceUniqueness,
        DiagnosticInvariant::EvidenceMatchInvalid,
        DiagnosticInvariant::CoverageMismatch,
        DiagnosticInvariant::ManifestSummaryInvalid,
        DiagnosticInvariant::ExclusionInvalid,
        DiagnosticInvariant::VersionIncomplete,
        DiagnosticInvariant::OrderingInvalid,
        DiagnosticInvariant::ModelOutputInvalid,
        DiagnosticInvariant::PayloadInvariantInvalid,
    ];
    assert_eq!(invariants.len(), DIAGNOSTIC_INVARIANTS.len());
    let actual_invariants: BTreeSet<&str> = invariants.iter().map(|item| item.as_str()).collect();
    let expected_invariants: BTreeSet<&str> = DIAGNOSTIC_INVARIANTS.iter().copied().collect();
    assert_eq!(actual_invariants, expected_invariants);
    for invariant in invariants {
        let text = invariant.as_str();
        assert_eq!(text.parse::<DiagnosticInvariant>(), Ok(invariant));
        let diagnostic = ErrorDiagnostic::new(
            DiagnosticCause::CoreOutputInvariantFailed,
            Some(invariant),
            None,
            None,
        );
        assert_eq!(diagnostic.invariant, Some(invariant));
        assert_eq!(diagnostic.stage, DiagnosticStage::CoreOutputValidation);
        assert!(!diagnostic.retryable);
        assert_eq!(diagnostic.code(), "core_output_invalid");
    }
    for invalid in [
        "",
        "PairIdentity",
        "unknown",
        "fully_explained",
        "pair-identity",
    ] {
        assert!(
            invalid.parse::<DiagnosticInvariant>().is_err(),
            "unexpected invariant parse: {invalid:?}"
        );
    }

    let minimal = ErrorDiagnostic::new(
        DiagnosticCause::StorageUnavailable,
        Some(DiagnosticInvariant::PairIdentity),
        None,
        None,
    );
    let raw = serde_json::to_value(&minimal).expect("serialize minimal diagnostic");
    assert_eq!(
        raw,
        json!({"stage": "persistence", "cause": "storage_unavailable", "retryable": true})
    );
    assert_eq!(
        serde_json::from_value::<ErrorDiagnostic>(raw).expect("deserialize minimal diagnostic"),
        minimal
    );

    let full = ErrorDiagnostic::new(
        DiagnosticCause::CoreOutputInvariantFailed,
        Some(DiagnosticInvariant::EvidenceSpanBounds),
        Some("run-1".to_owned()),
        Some("pair-1".to_owned()),
    );
    let raw = serde_json::to_value(&full).expect("serialize full diagnostic");
    assert_eq!(
        raw,
        json!({
            "stage": "core_output_validation",
            "cause": "core_output_invariant_failed",
            "invariant": "evidence_span_bounds",
            "retryable": false,
            "run_id": "run-1",
            "pair_id": "pair-1"
        })
    );
    assert_eq!(
        serde_json::from_value::<ErrorDiagnostic>(raw).expect("deserialize full diagnostic"),
        full
    );

    for invalid in [
        json!({"stage": "persistence", "cause": "storage_unavailable", "retryable": true, "extra": true}),
        json!({"stage": "persistence", "cause": "storage_unavailable", "retryable": true, "invariant": null}),
        json!({"stage": "persistence", "cause": "storage_unavailable", "retryable": true, "run_id": null}),
        json!({"stage": "persistence", "cause": "storage_unavailable", "retryable": true, "pair_id": null}),
        json!({"stage": "persistence", "cause": "storage_unavailable"}),
        json!({"stage": "unknown", "cause": "storage_unavailable", "retryable": true}),
        json!({"stage": "persistence", "cause": "unknown", "retryable": true}),
        json!({"stage": "core_output_validation", "cause": "core_output_invariant_failed", "retryable": false, "invariant": "unknown"}),
    ] {
        assert!(
            serde_json::from_value::<ErrorDiagnostic>(invalid.clone()).is_err(),
            "invalid diagnostic accepted: {invalid}"
        );
    }

    let detail = ErrorDetail {
        code: Code("internal_error".to_owned()),
        message: "脱敏错误。".to_owned(),
        request_id: Id("req-1".to_owned()),
        field_errors: None,
        diagnostic: None,
    };
    let raw = serde_json::to_value(ErrorResponse {
        error: detail.clone(),
    })
    .expect("serialize error without diagnostic");
    assert!(
        raw["error"].get("diagnostic").is_none(),
        "absent diagnostic must be omitted: {raw}"
    );
    let with_diagnostic = ErrorResponse {
        error: ErrorDetail {
            diagnostic: Some(minimal.clone()),
            ..detail
        },
    };
    let raw = serde_json::to_value(&with_diagnostic).expect("serialize error with diagnostic");
    assert_eq!(
        raw["error"]["diagnostic"],
        serde_json::to_value(&minimal).expect("minimal diagnostic JSON")
    );
}

#[test]
fn risk_assessment_schemas_enforce_variant_constraints() {
    let doc = document();

    assert_closed_object(
        &doc,
        "SupportScope",
        &["in_domain", "support_count", "modality", "languages"],
        &["length_regime", "cohort_size_regime", "assignment_family"],
        &[],
        &[],
    );
    let scope = schema(&doc, "SupportScope");
    assert_type(&doc, "SupportScope.in_domain", prop(scope, "in_domain"), "boolean");
    assert_type(
        &doc,
        "SupportScope.support_count",
        prop(scope, "support_count"),
        "integer",
    );
    assert_array_items_string_enum(
        &doc,
        "SupportScope.modality",
        prop(scope, "modality"),
        &["text", "code", "mixed"],
    );
    assert_array_items_non_empty_string(
        &doc,
        "SupportScope.languages",
        prop(scope, "languages"),
    );
    for field in ["length_regime", "cohort_size_regime", "assignment_family"] {
        assert_refs(
            prop(scope, field),
            &format!("SupportScope.{field}"),
            &["Id"],
        );
    }

    let risk = schema(&doc, "RiskAssessment");
    let discriminator = risk
        .get("discriminator")
        .and_then(Value::as_object)
        .expect("RiskAssessment discriminator");
    assert_eq!(
        discriminator.get("propertyName").and_then(Value::as_str),
        Some("status")
    );
    let mapping = discriminator
        .get("mapping")
        .and_then(Value::as_object)
        .expect("RiskAssessment discriminator mapping");
    assert_eq!(
        mapping.get("calibrated").and_then(Value::as_str),
        Some("#/components/schemas/CalibratedRiskAssessment")
    );
    assert_eq!(
        mapping.get("uncalibrated").and_then(Value::as_str),
        Some("#/components/schemas/UncalibratedRiskAssessment")
    );
    assert_eq!(mapping.len(), 2);
    let branches = risk
        .get("oneOf")
        .or_else(|| risk.get("anyOf"))
        .and_then(Value::as_array)
        .expect("RiskAssessment must have oneOf/anyOf variants");
    assert_eq!(branches.len(), 2);
    assert_refs(
        risk,
        "RiskAssessment",
        &["CalibratedRiskAssessment", "UncalibratedRiskAssessment"],
    );

    assert_closed_object(
        &doc,
        "CalibratedRiskAssessment",
        &[
            "status",
            "ordinal_score",
            "calibration_version",
            "threshold_version",
            "copying_positive_likelihood",
            "uncertainty",
            "target",
            "reference_population",
            "base_rate",
            "support_scope",
        ],
        &[],
        &[],
        &["review_priority_band"],
    );
    let calibrated = schema(&doc, "CalibratedRiskAssessment");
    assert_enum_values(
        &doc,
        "CalibratedRiskAssessment.status",
        prop(calibrated, "status"),
        &["calibrated"],
    );
    assert_type(
        &doc,
        "CalibratedRiskAssessment.ordinal_score",
        prop(calibrated, "ordinal_score"),
        "number",
    );
    assert_refs(
        prop(calibrated, "review_priority_band"),
        "CalibratedRiskAssessment.review_priority_band",
        &["Id"],
    );
    let calibration_version = prop(calibrated, "calibration_version");
    assert_refs(
        calibration_version,
        "CalibratedRiskAssessment.calibration_version",
        &["Id"],
    );
    assert!(
        !allows_null(&doc, calibration_version),
        "calibrated calibration_version must be non-null"
    );
    assert_refs(
        prop(calibrated, "threshold_version"),
        "CalibratedRiskAssessment.threshold_version",
        &["Id"],
    );
    assert_refs(
        prop(calibrated, "copying_positive_likelihood"),
        "CalibratedRiskAssessment.copying_positive_likelihood",
        &["Unit"],
    );
    assert_refs(
        prop(calibrated, "uncertainty"),
        "CalibratedRiskAssessment.uncertainty",
        &["RiskUncertainty"],
    );
    assert_enum_values(
        &doc,
        "CalibratedRiskAssessment.target",
        prop(calibrated, "target"),
        &["copying_positive"],
    );
    assert_refs(
        prop(calibrated, "reference_population"),
        "CalibratedRiskAssessment.reference_population",
        &["Id"],
    );
    assert_refs(
        prop(calibrated, "base_rate"),
        "CalibratedRiskAssessment.base_rate",
        &["Unit"],
    );
    assert_refs(
        prop(calibrated, "support_scope"),
        "CalibratedRiskAssessment.support_scope",
        &["SupportScope"],
    );

    assert_closed_object(
        &doc,
        "UncalibratedRiskAssessment",
        &["status", "ordinal_score", "threshold_version", "caveats"],
        &["calibration_version"],
        &[],
        &["review_priority_band"],
    );
    let uncalibrated = schema(&doc, "UncalibratedRiskAssessment");
    assert_enum_values(
        &doc,
        "UncalibratedRiskAssessment.status",
        prop(uncalibrated, "status"),
        &["uncalibrated"],
    );
    assert_type(
        &doc,
        "UncalibratedRiskAssessment.ordinal_score",
        prop(uncalibrated, "ordinal_score"),
        "number",
    );
    assert_refs(
        prop(uncalibrated, "review_priority_band"),
        "UncalibratedRiskAssessment.review_priority_band",
        &["Id"],
    );
    assert_refs(
        prop(uncalibrated, "calibration_version"),
        "UncalibratedRiskAssessment.calibration_version",
        &["Id"],
    );
    assert_refs(
        prop(uncalibrated, "threshold_version"),
        "UncalibratedRiskAssessment.threshold_version",
        &["Id"],
    );
    let caveats = prop(uncalibrated, "caveats");
    assert_min_items(&doc, "UncalibratedRiskAssessment.caveats", caveats, 1);
    assert_string_array(&doc, "UncalibratedRiskAssessment.caveats", caveats);

    assert_closed_object(
        &doc,
        "RawSimilarity",
        &["localized_strength"],
        &["matched_coverage_left", "matched_coverage_right"],
        &[],
        &[],
    );
    let raw = schema(&doc, "RawSimilarity");
    for field in [
        "localized_strength",
        "matched_coverage_left",
        "matched_coverage_right",
    ] {
        assert_refs(prop(raw, field), &format!("RawSimilarity.{field}"), &["Unit"]);
    }
    assert!(!contains_property_key(raw, "overall"));
    assert!(!contains_property_key(raw, "measure_version"));

    assert_closed_object(
        &doc,
        "CohortRelative",
        &[
            "baseline_id",
            "baseline_kind",
            "small_cohort_caveat",
            "contaminated_fallback",
        ],
        &["robust_z", "percentile"],
        &[],
        &[],
    );
    let relative = schema(&doc, "CohortRelative");
    assert_refs(
        prop(relative, "baseline_id"),
        "CohortRelative.baseline_id",
        &["Id"],
    );
    assert_enum_values(
        &doc,
        "CohortRelative.baseline_kind",
        prop(relative, "baseline_kind"),
        &["cohort_empirical", "pooled_prior", "template_aware_prior"],
    );
    assert_type(&doc, "CohortRelative.robust_z", prop(relative, "robust_z"), "number");
    let percentile = prop(relative, "percentile");
    assert_type(&doc, "CohortRelative.percentile", percentile, "number");
    assert_string_bound(&doc, "CohortRelative.percentile", percentile, "minimum", 0.0);
    assert_string_bound(&doc, "CohortRelative.percentile", percentile, "maximum", 100.0);
    assert!(!contains_property_key(relative, "caveats"));

    assert_closed_object(
        &doc,
        "AlternativeExplanation",
        &["flag", "confidence", "summary"],
        &["cited_registry_id"],
        &[],
        &[],
    );
    let explanation = schema(&doc, "AlternativeExplanation");
    assert_enum_values(
        &doc,
        "AlternativeExplanation.flag",
        prop(explanation, "flag"),
        &[
            "shared_source",
            "boilerplate",
            "permitted_collaboration",
            "repeated_across_cohort",
        ],
    );
    assert_refs(
        prop(explanation, "confidence"),
        "AlternativeExplanation.confidence",
        &["Unit"],
    );
    assert_refs(
        prop(explanation, "cited_registry_id"),
        "AlternativeExplanation.cited_registry_id",
        &["Id"],
    );
    assert_refs(
        prop(explanation, "summary"),
        "AlternativeExplanation.summary",
        &["Id"],
    );
}

#[test]
fn coverage_schemas_enforce_ledger_constraints() {
    let doc = document();

    assert_closed_object(
        &doc,
        "CoverageBreakdown",
        &[
            "blocking",
            "budget",
            "invalid_content",
            "excluded_scope",
            "unsupported_media",
            "other",
        ],
        &[],
        &[],
        &[],
    );
    let breakdown = schema(&doc, "CoverageBreakdown");
    for field in [
        "blocking",
        "budget",
        "invalid_content",
        "excluded_scope",
        "unsupported_media",
        "other",
    ] {
        assert_type(
            &doc,
            &format!("CoverageBreakdown.{field}"),
            prop(breakdown, field),
            "integer",
        );
    }

    assert_closed_object(
        &doc,
        "CoverageInclusion",
        &["rule_version", "rules", "enumeration"],
        &[],
        &[],
        &[],
    );
    let inclusion = schema(&doc, "CoverageInclusion");
    assert_refs(
        prop(inclusion, "rule_version"),
        "CoverageInclusion.rule_version",
        &["Id"],
    );
    let rules = prop(inclusion, "rules");
    assert_min_items(&doc, "CoverageInclusion.rules", rules, 1);
    assert_string_array(&doc, "CoverageInclusion.rules", rules);

    let enumeration_node = prop(inclusion, "enumeration");
    assert_closed_object_node(
        &doc,
        "CoverageInclusion.enumeration",
        enumeration_node,
        &["endpoint", "query"],
        &[],
        &[],
        &[],
    );
    let enumeration = resolve(&doc, enumeration_node);
    assert_enum_values(
        &doc,
        "CoverageInclusion.enumeration.endpoint",
        prop(enumeration, "endpoint"),
        &["/api/v1/runs/{run_id}/pairs"],
    );
    let query_node = prop(enumeration, "query");
    assert_closed_object_node(
        &doc,
        "CoverageInclusion.enumeration.query",
        query_node,
        &["status"],
        &[],
        &[],
        &[],
    );
    let query = resolve(&doc, query_node);
    assert_enum_values(
        &doc,
        "CoverageInclusion.enumeration.query.status",
        prop(query, "status"),
        &["not_evaluated"],
    );

    assert_closed_object(
        &doc,
        "CandidateRecall",
        &["status"],
        &["method_version", "estimate", "uncertainty", "blind_spots"],
        &[],
        &[],
    );
    let recall = schema(&doc, "CandidateRecall");
    assert_enum_values(
        &doc,
        "CandidateRecall.status",
        prop(recall, "status"),
        &["estimated", "unknown"],
    );
    assert_refs(
        prop(recall, "method_version"),
        "CandidateRecall.method_version",
        &["Id"],
    );
    assert_refs(
        prop(recall, "estimate"),
        "CandidateRecall.estimate",
        &["Unit"],
    );
    assert_refs(
        prop(recall, "uncertainty"),
        "CandidateRecall.uncertainty",
        &["UncertaintyInterval"],
    );
    assert_string_array(&doc, "CandidateRecall.blind_spots", prop(recall, "blind_spots"));

    assert_closed_object(
        &doc,
        "CoverageLedger",
        &[
            "mode",
            "coverage_complete",
            "incomplete_coverage",
            "eligible_pairs",
            "candidate_pairs",
            "evaluated_pairs",
            "partial_pairs",
            "not_evaluated_pairs",
            "not_evaluated_by_reason",
            "inclusion",
            "candidate_recall",
        ],
        &["approximate_index"],
        &[],
        &[],
    );
    let ledger = schema(&doc, "CoverageLedger");
    assert_refs(prop(ledger, "mode"), "CoverageLedger.mode", &["Mode"]);
    for field in ["coverage_complete", "incomplete_coverage"] {
        assert_type(
            &doc,
            &format!("CoverageLedger.{field}"),
            prop(ledger, field),
            "boolean",
        );
    }
    for field in [
        "eligible_pairs",
        "candidate_pairs",
        "evaluated_pairs",
        "partial_pairs",
        "not_evaluated_pairs",
    ] {
        assert_type(
            &doc,
            &format!("CoverageLedger.{field}"),
            prop(ledger, field),
            "integer",
        );
    }
    assert_refs(
        prop(ledger, "not_evaluated_by_reason"),
        "CoverageLedger.not_evaluated_by_reason",
        &["CoverageBreakdown"],
    );
    assert_refs(
        prop(ledger, "inclusion"),
        "CoverageLedger.inclusion",
        &["CoverageInclusion"],
    );
    assert_refs(
        prop(ledger, "candidate_recall"),
        "CoverageLedger.candidate_recall",
        &["CandidateRecall"],
    );
    assert_refs(
        prop(ledger, "approximate_index"),
        "CoverageLedger.approximate_index",
        &["CandidateIndexSpec"],
    );
    assert!(!contains_property_key(ledger, "scope"));
}

#[test]
fn evidence_and_response_boundary_constraints() {
    let doc = document();

    let evidence_span_required = [
        "side",
        "provenance",
        "file_id",
        "content_sha256",
        "start_byte",
        "end_byte",
        "byte_length",
        "excerpt_sha256",
        "excerpt_length",
        "location_status",
        "view_id",
    ];
    let evidence_span_nullable = [
        "line_start",
        "column_start",
        "line_end",
        "column_end",
        "chunk_id",
    ];
    assert_closed_object(
        &doc,
        "EvidenceSpan",
        &evidence_span_required,
        &evidence_span_nullable,
        &[],
        &[],
    );
    let span = schema(&doc, "EvidenceSpan");
    assert_enum_values(
        &doc,
        "EvidenceSpan.side",
        prop(span, "side"),
        &["left", "right"],
    );
    assert_enum_values(
        &doc,
        "EvidenceSpan.provenance",
        prop(span, "provenance"),
        &["chunk", "exact_file"],
    );
    assert_enum_values(
        &doc,
        "EvidenceSpan.location_status",
        prop(span, "location_status"),
        &["available", "unavailable"],
    );
    assert_refs(prop(span, "file_id"), "EvidenceSpan.file_id", &["Id"]);
    assert_refs(
        prop(span, "content_sha256"),
        "EvidenceSpan.content_sha256",
        &["Sha256"],
    );
    assert_refs(
        prop(span, "excerpt_sha256"),
        "EvidenceSpan.excerpt_sha256",
        &["Sha256"],
    );
    assert_refs(prop(span, "view_id"), "EvidenceSpan.view_id", &["Id"]);
    assert_refs(prop(span, "chunk_id"), "EvidenceSpan.chunk_id", &["Id"]);
    assert_type(
        &doc,
        "EvidenceSpan.start_byte",
        prop(span, "start_byte"),
        "integer",
    );
    for field in ["end_byte", "byte_length", "excerpt_length"] {
        let node = prop(span, field);
        assert_type(&doc, &format!("EvidenceSpan.{field}"), node, "integer");
        assert_string_bound(&doc, &format!("EvidenceSpan.{field}"), node, "minimum", 1.0);
    }
    for field in ["line_start", "column_start", "line_end", "column_end"] {
        let node = prop(span, field);
        assert_type(&doc, &format!("EvidenceSpan.{field}"), node, "integer");
        assert_string_bound(&doc, &format!("EvidenceSpan.{field}"), node, "minimum", 1.0);
    }

    assert_closed_object(
        &doc,
        "EvidenceAnnotation",
        &["kind"],
        &[],
        &["registry_id", "collaboration_id"],
        &[],
    );
    let annotation = schema(&doc, "EvidenceAnnotation");
    assert_enum_values(
        &doc,
        "EvidenceAnnotation.kind",
        prop(annotation, "kind"),
        &[
            "shared_source",
            "permitted_collaboration",
            "boilerplate",
            "repeated_across_cohort",
        ],
    );
    assert_refs(
        prop(annotation, "registry_id"),
        "EvidenceAnnotation.registry_id",
        &["Id"],
    );
    assert_refs(
        prop(annotation, "collaboration_id"),
        "EvidenceAnnotation.collaboration_id",
        &["Id"],
    );

    assert_closed_object(
        &doc,
        "EvidenceMatch",
        &["evidence_id", "left", "right", "annotations"],
        &[],
        &[],
        &[],
    );
    let evidence_match = schema(&doc, "EvidenceMatch");
    assert_refs(
        prop(evidence_match, "evidence_id"),
        "EvidenceMatch.evidence_id",
        &["Id"],
    );
    assert_refs(prop(evidence_match, "left"), "EvidenceMatch.left", &["EvidenceSpan"]);
    assert_refs(
        prop(evidence_match, "right"),
        "EvidenceMatch.right",
        &["EvidenceSpan"],
    );
    assert_array_items(
        &doc,
        "EvidenceMatch.annotations",
        prop(evidence_match, "annotations"),
        "EvidenceAnnotation",
    );
    for forbidden in [
        "match_strength",
        "boilerplate_annotation",
        "cited_registry_id",
        "is_top_evidence",
    ] {
        assert!(
            !contains_property_key(evidence_match, forbidden),
            "EvidenceMatch must not declare {forbidden}"
        );
    }

    let mut verified_span_fields: Vec<&str> = evidence_span_required.to_vec();
    verified_span_fields.push("excerpt_base64");
    assert_closed_object(
        &doc,
        "VerifiedEvidenceSpan",
        &verified_span_fields,
        &evidence_span_nullable,
        &[],
        &[],
    );
    let verified = schema(&doc, "VerifiedEvidenceSpan");
    assert_enum_values(
        &doc,
        "VerifiedEvidenceSpan.side",
        prop(verified, "side"),
        &["left", "right"],
    );
    assert_enum_values(
        &doc,
        "VerifiedEvidenceSpan.provenance",
        prop(verified, "provenance"),
        &["chunk", "exact_file"],
    );
    let excerpt = prop(verified, "excerpt_base64");
    assert_type(&doc, "VerifiedEvidenceSpan.excerpt_base64", excerpt, "string");
    assert_string_bound(
        &doc,
        "VerifiedEvidenceSpan.excerpt_base64",
        excerpt,
        "minLength",
        1.0,
    );

    assert_closed_object(
        &doc,
        "VerifiedEvidenceMatch",
        &["evidence_id", "left", "right", "annotations"],
        &[],
        &[],
        &[],
    );
    let verified_match = schema(&doc, "VerifiedEvidenceMatch");
    assert_refs(
        prop(verified_match, "evidence_id"),
        "VerifiedEvidenceMatch.evidence_id",
        &["Id"],
    );
    assert_refs(
        prop(verified_match, "left"),
        "VerifiedEvidenceMatch.left",
        &["VerifiedEvidenceSpan"],
    );
    assert_refs(
        prop(verified_match, "right"),
        "VerifiedEvidenceMatch.right",
        &["VerifiedEvidenceSpan"],
    );
    assert_array_items(
        &doc,
        "VerifiedEvidenceMatch.annotations",
        prop(verified_match, "annotations"),
        "EvidenceAnnotation",
    );
    for forbidden in [
        "match_strength",
        "boilerplate_annotation",
        "cited_registry_id",
        "is_top_evidence",
    ] {
        assert!(
            !contains_property_key(verified_match, forbidden),
            "VerifiedEvidenceMatch must not declare {forbidden}"
        );
    }

    let pair_record_fields = [
        "pair_id",
        "left_submission_id",
        "right_submission_id",
        "mode",
        "status",
        "reason_codes",
        "alternative_explanations",
        "fully_explained",
        "evidence_count",
        "review_status",
        "versions",
    ];
    assert_closed_object(
        &doc,
        "PairRecord",
        &pair_record_fields,
        &["raw_similarity", "cohort_relative", "calibrated_risk"],
        &[],
        &[],
    );
    let record = schema(&doc, "PairRecord");
    assert_refs(prop(record, "pair_id"), "PairRecord.pair_id", &["Id"]);
    assert_refs(
        prop(record, "left_submission_id"),
        "PairRecord.left_submission_id",
        &["Id"],
    );
    assert_refs(
        prop(record, "right_submission_id"),
        "PairRecord.right_submission_id",
        &["Id"],
    );
    assert_refs(prop(record, "mode"), "PairRecord.mode", &["Mode"]);
    assert_refs(prop(record, "status"), "PairRecord.status", &["PairStatus"]);
    assert_array_items(&doc, "PairRecord.reason_codes", prop(record, "reason_codes"), "ReasonCode");
    assert_refs(
        prop(record, "raw_similarity"),
        "PairRecord.raw_similarity",
        &["RawSimilarity"],
    );
    assert_refs(
        prop(record, "cohort_relative"),
        "PairRecord.cohort_relative",
        &["CohortRelative"],
    );
    assert_refs(
        prop(record, "calibrated_risk"),
        "PairRecord.calibrated_risk",
        &["RiskAssessment"],
    );
    assert_array_items(
        &doc,
        "PairRecord.alternative_explanations",
        prop(record, "alternative_explanations"),
        "AlternativeExplanation",
    );
    assert_type(
        &doc,
        "PairRecord.fully_explained",
        prop(record, "fully_explained"),
        "boolean",
    );
    assert_type(
        &doc,
        "PairRecord.evidence_count",
        prop(record, "evidence_count"),
        "integer",
    );
    assert_enum_values(
        &doc,
        "PairRecord.review_status",
        prop(record, "review_status"),
        &["unreviewed", "reviewed"],
    );
    assert_refs(
        prop(record, "versions"),
        "PairRecord.versions",
        &["VersionManifest"],
    );
    assert!(!contains_property_key(record, "scope"));

    assert_closed_object(
        &doc,
        "PairDetail",
        &[
            "pair_id",
            "left_submission_id",
            "right_submission_id",
            "mode",
            "status",
            "reason_codes",
            "alternative_explanations",
            "fully_explained",
            "evidence_count",
            "review_status",
            "versions",
            "evidence",
            "reviews",
        ],
        &["raw_similarity", "cohort_relative", "calibrated_risk"],
        &[],
        &[],
    );
    let detail = schema(&doc, "PairDetail");
    assert_array_items(
        &doc,
        "PairDetail.evidence",
        prop(detail, "evidence"),
        "VerifiedEvidenceMatch",
    );
    assert_array_items(
        &doc,
        "PairDetail.reviews",
        prop(detail, "reviews"),
        "PairReview",
    );

    assert_no_properties_in_reachable(
        &doc,
        "PairRecord",
        CONTENT_HASH_FIELDS,
        LIST_FORBIDDEN_SCHEMAS,
    );
    assert_no_properties_in_reachable(
        &doc,
        "PairPage",
        CONTENT_HASH_FIELDS,
        LIST_FORBIDDEN_SCHEMAS,
    );
    assert_no_properties_in_reachable(
        &doc,
        "RunDetail",
        CONTENT_HASH_FIELDS,
        &[
            "VerifiedEvidenceSpan",
            "VerifiedEvidenceMatch",
            "PairDetail",
            "SubmissionFile",
            "SharedSource",
            "RunManifest",
        ],
    );
    assert_no_properties_in_reachable(
        &doc,
        "CoverageLedger",
        CONTENT_HASH_FIELDS,
        NO_VERIFIED_SCHEMAS,
    );
    assert_no_properties_in_reachable(
        &doc,
        "ErrorResponse",
        CONTENT_HASH_FIELDS,
        NO_VERIFIED_SCHEMAS,
    );

    let mut excerpt_owners = BTreeSet::new();
    let mut content_base64_owners = BTreeSet::new();
    for name in doc
        .get("components")
        .and_then(|components| components.get("schemas"))
        .and_then(Value::as_object)
        .expect("components.schemas")
        .keys()
    {
        let node = schema(&doc, name);
        if contains_property_key(node, "excerpt_base64") {
            excerpt_owners.insert(name.clone());
        }
        if contains_property_key(node, "content_base64") {
            content_base64_owners.insert(name.clone());
        }
    }
    assert_eq!(
        excerpt_owners,
        BTreeSet::from(["VerifiedEvidenceSpan".to_owned()]),
        "excerpt_base64 must be declared only on VerifiedEvidenceSpan"
    );
    assert_eq!(
        content_base64_owners,
        BTreeSet::from(["SubmissionFile".to_owned()]),
        "content_base64 must be declared only on SubmissionFile"
    );

    let run_detail = schema(&doc, "RunDetail");
    assert_refs(
        prop(run_detail, "manifest"),
        "RunDetail.manifest",
        &["ManifestSummary"],
    );
    assert_refs(
        prop(run_detail, "exclusions"),
        "RunDetail.exclusions",
        &["ExclusionLedger"],
    );
    let manifest_summary = schema(&doc, "ManifestSummary");
    assert_closed_object(
        &doc,
        "ManifestSummary",
        &["schema_version", "policy_version", "run_id", "mode"],
        &["candidate_policy"],
        &["languages", "shared_sources"],
        &[],
    );
    assert_refs(
        prop(manifest_summary, "schema_version"),
        "ManifestSummary.schema_version",
        &["Id"],
    );
    assert_refs(
        prop(manifest_summary, "policy_version"),
        "ManifestSummary.policy_version",
        &["Id"],
    );
    assert_refs(
        prop(manifest_summary, "run_id"),
        "ManifestSummary.run_id",
        &["Id"],
    );
    assert_refs(
        prop(manifest_summary, "mode"),
        "ManifestSummary.mode",
        &["Mode"],
    );
    assert_refs(
        prop(manifest_summary, "candidate_policy"),
        "ManifestSummary.candidate_policy",
        &["CandidatePolicy"],
    );
    assert_array_items_non_empty_string(
        &doc,
        "ManifestSummary.languages",
        prop(manifest_summary, "languages"),
    );
    assert_array_items(
        &doc,
        "ManifestSummary.shared_sources",
        prop(manifest_summary, "shared_sources"),
        "SharedSourceSummary",
    );
    assert!(!contains_property_key(manifest_summary, "files"));
    assert!(!contains_property_key(manifest_summary, "content_base64"));

    assert_closed_object(
        &doc,
        "SharedSourceSummary",
        &["registry_id", "provenance", "file_count"],
        &[],
        &[],
        &[],
    );
    let source_summary = schema(&doc, "SharedSourceSummary");
    assert_refs(
        prop(source_summary, "registry_id"),
        "SharedSourceSummary.registry_id",
        &["Id"],
    );
    assert_enum_values(
        &doc,
        "SharedSourceSummary.provenance",
        prop(source_summary, "provenance"),
        &[
            "starter_file",
            "template",
            "licensed_snippet",
            "common_library",
            "approved_prior_example",
        ],
    );
    let file_count = prop(source_summary, "file_count");
    assert_type(&doc, "SharedSourceSummary.file_count", file_count, "integer");
    assert_string_bound(
        &doc,
        "SharedSourceSummary.file_count",
        file_count,
        "minimum",
        1.0,
    );
    assert!(!contains_property_key(source_summary, "files"));
    assert!(!contains_property_key(source_summary, "content_base64"));
    assert!(!contains_property_key(source_summary, "content_sha256"));

    assert_closed_object(
        &doc,
        "ExclusionEntry",
        &["owner_kind", "owner_id", "reason", "code"],
        &["file_id", "path"],
        &[],
        &[],
    );
    let exclusion = schema(&doc, "ExclusionEntry");
    assert_enum_values(
        &doc,
        "ExclusionEntry.owner_kind",
        prop(exclusion, "owner_kind"),
        &["submission", "shared_source"],
    );
    assert_refs(
        prop(exclusion, "owner_id"),
        "ExclusionEntry.owner_id",
        &["Id"],
    );
    assert_refs(prop(exclusion, "file_id"), "ExclusionEntry.file_id", &["Id"]);
    assert_refs(prop(exclusion, "path"), "ExclusionEntry.path", &["SafePath"]);
    assert_refs(
        prop(exclusion, "reason"),
        "ExclusionEntry.reason",
        &["ExclusionReason"],
    );
    assert_refs(prop(exclusion, "code"), "ExclusionEntry.code", &["Code"]);
    assert!(!contains_property_key(exclusion, "submission_id"));

    assert_closed_object(
        &doc,
        "ExclusionLedger",
        &["items", "total"],
        &[],
        &[],
        &[],
    );
    let ledger = schema(&doc, "ExclusionLedger");
    assert_array_items(
        &doc,
        "ExclusionLedger.items",
        prop(ledger, "items"),
        "ExclusionEntry",
    );
    assert_type(&doc, "ExclusionLedger.total", prop(ledger, "total"), "integer");
}

#[test]
fn review_and_pagination_schemas_match_contract() {
    let doc = document();

    assert_closed_object(
        &doc,
        "PairReviewRequest",
        &[
            "disposition",
            "rationale",
            "supporting_evidence_ids",
            "definition_version",
        ],
        &[],
        &[],
        &[],
    );
    let request = schema(&doc, "PairReviewRequest");
    assert_refs(
        prop(request, "disposition"),
        "PairReviewRequest.disposition",
        &["Disposition"],
    );
    let rationale = prop(request, "rationale");
    assert_type(&doc, "PairReviewRequest.rationale", rationale, "string");
    assert_string_bound(&doc, "PairReviewRequest.rationale", rationale, "minLength", 1.0);
    assert_string_bound(&doc, "PairReviewRequest.rationale", rationale, "maxLength", 4000.0);
    assert_array_items(
        &doc,
        "PairReviewRequest.supporting_evidence_ids",
        prop(request, "supporting_evidence_ids"),
        "Id",
    );
    assert_refs(
        prop(request, "definition_version"),
        "PairReviewRequest.definition_version",
        &["Id"],
    );
    assert!(
        !contains_property_key(request, "reviewer_id"),
        "reviewer identity must come from the authenticated session, not the request"
    );
    assert!(
        !contains_property_key(request, "advisory_only"),
        "advisory_only is response-only"
    );

    assert_closed_object(
        &doc,
        "PairReview",
        &[
            "review_id",
            "run_id",
            "pair_id",
            "disposition",
            "rationale",
            "supporting_evidence_ids",
            "definition_version",
            "reviewer_id",
            "reviewed_at",
            "advisory_only",
        ],
        &[],
        &[],
        &[],
    );
    let review = schema(&doc, "PairReview");
    assert_refs(
        prop(review, "disposition"),
        "PairReview.disposition",
        &["Disposition"],
    );
    let rationale = prop(review, "rationale");
    assert_string_bound(&doc, "PairReview.rationale", rationale, "minLength", 1.0);
    assert_string_bound(&doc, "PairReview.rationale", rationale, "maxLength", 4000.0);
    assert_array_items(
        &doc,
        "PairReview.supporting_evidence_ids",
        prop(review, "supporting_evidence_ids"),
        "Id",
    );
    assert_refs(
        prop(review, "reviewer_id"),
        "PairReview.reviewer_id",
        &["Id"],
    );
    assert_refs(
        prop(review, "reviewed_at"),
        "PairReview.reviewed_at",
        &["Timestamp"],
    );
    assert_true_only(
        &doc,
        "PairReview.advisory_only",
        prop(review, "advisory_only"),
    );

    assert_closed_object(
        &doc,
        "PairPage",
        &[
            "items",
            "page",
            "limit",
            "total",
            "view",
            "ordering",
            "coverage_caveats",
        ],
        &[],
        &[],
        &[],
    );
    let page = schema(&doc, "PairPage");
    assert_array_items(&doc, "PairPage.items", prop(page, "items"), "PairRecord");
    let page_number = prop(page, "page");
    assert_type(&doc, "PairPage.page", page_number, "integer");
    assert_string_bound(&doc, "PairPage.page", page_number, "minimum", 1.0);
    let limit = prop(page, "limit");
    assert_type(&doc, "PairPage.limit", limit, "integer");
    assert_string_bound(&doc, "PairPage.limit", limit, "minimum", 1.0);
    assert_string_bound(&doc, "PairPage.limit", limit, "maximum", 200.0);
    assert_type(&doc, "PairPage.total", prop(page, "total"), "integer");
    assert_refs(prop(page, "view"), "PairPage.view", &["View"]);

    let ordering_node = prop(page, "ordering");
    assert_closed_object_node(
        &doc,
        "PairPage.ordering",
        ordering_node,
        &["by", "tie_breaker"],
        &[],
        &[],
        &[],
    );
    let ordering = resolve(&doc, ordering_node);
    assert_enum_values(
        &doc,
        "PairPage.ordering.by",
        prop(ordering, "by"),
        &["review_priority", "pair_id"],
    );
    assert_enum_values(
        &doc,
        "PairPage.ordering.tie_breaker",
        prop(ordering, "tie_breaker"),
        &["pair_id"],
    );
    assert_string_array(
        &doc,
        "PairPage.coverage_caveats",
        prop(page, "coverage_caveats"),
    );
    assert!(!contains_property_key(page, "next_cursor"));
    assert!(!contains_property_key(page, "page_size"));

    let pair_page_refs = reachable_component_schemas(&doc, "PairPage");
    assert!(
        pair_page_refs.contains("PairRecord"),
        "PairPage.items must use PairRecord"
    );
}

#[test]
fn manifest_input_and_version_schemas_match_contract() {
    let doc = document();

    assert_closed_object(
        &doc,
        "SubmissionFile",
        &[
            "file_id",
            "path",
            "media_type",
            "content_base64",
            "content_sha256",
        ],
        &[],
        &[],
        &[],
    );
    let file = schema(&doc, "SubmissionFile");
    assert_refs(prop(file, "file_id"), "SubmissionFile.file_id", &["Id"]);
    assert_refs(prop(file, "path"), "SubmissionFile.path", &["SafePath"]);
    assert_enum_values(
        &doc,
        "SubmissionFile.media_type",
        prop(file, "media_type"),
        &["text", "code", "mixed"],
    );
    let content_b64 = prop(file, "content_base64");
    assert_type(&doc, "SubmissionFile.content_base64", content_b64, "string");
    assert_string_bound(
        &doc,
        "SubmissionFile.content_base64",
        content_b64,
        "minLength",
        1.0,
    );
    assert_refs(
        prop(file, "content_sha256"),
        "SubmissionFile.content_sha256",
        &["Sha256"],
    );

    assert_closed_object(
        &doc,
        "SubmissionInput",
        &["submission_id", "files"],
        &[],
        &["author_key"],
        &[],
    );
    let submission = schema(&doc, "SubmissionInput");
    assert_refs(
        prop(submission, "submission_id"),
        "SubmissionInput.submission_id",
        &["Id"],
    );
    assert_refs(
        prop(submission, "author_key"),
        "SubmissionInput.author_key",
        &["Id"],
    );
    let files = prop(submission, "files");
    assert_min_items(&doc, "SubmissionInput.files", files, 1);
    assert_array_items(&doc, "SubmissionInput.files", files, "SubmissionFile");

    assert_closed_object(
        &doc,
        "CandidateIndexSpec",
        &["version", "parameters"],
        &[],
        &[],
        &[],
    );
    let index_spec = schema(&doc, "CandidateIndexSpec");
    assert_refs(
        prop(index_spec, "version"),
        "CandidateIndexSpec.version",
        &["Id"],
    );
    assert_refs(
        prop(index_spec, "parameters"),
        "CandidateIndexSpec.parameters",
        &["ScalarMap"],
    );

    assert_closed_object(
        &doc,
        "CandidatePolicy",
        &["signals", "blocking_policy_version"],
        &["budget_pair_ceiling", "approximate_index"],
        &[],
        &[],
    );
    let policy = schema(&doc, "CandidatePolicy");
    let signals = prop(policy, "signals");
    assert_min_items(&doc, "CandidatePolicy.signals", signals, 2);
    assert_array_items_string_enum(
        &doc,
        "CandidatePolicy.signals",
        signals,
        &["exact_hash", "lexical_fingerprint", "encoder_retrieval"],
    );
    assert_type(
        &doc,
        "CandidatePolicy.budget_pair_ceiling",
        prop(policy, "budget_pair_ceiling"),
        "integer",
    );
    assert_refs(
        prop(policy, "blocking_policy_version"),
        "CandidatePolicy.blocking_policy_version",
        &["Id"],
    );
    assert_refs(
        prop(policy, "approximate_index"),
        "CandidatePolicy.approximate_index",
        &["CandidateIndexSpec"],
    );

    assert_closed_object(
        &doc,
        "SharedSource",
        &["registry_id", "provenance", "files"],
        &[],
        &[],
        &[],
    );
    let source = schema(&doc, "SharedSource");
    assert_refs(
        prop(source, "registry_id"),
        "SharedSource.registry_id",
        &["Id"],
    );
    assert_enum_values(
        &doc,
        "SharedSource.provenance",
        prop(source, "provenance"),
        &[
            "starter_file",
            "template",
            "licensed_snippet",
            "common_library",
            "approved_prior_example",
        ],
    );
    let files = prop(source, "files");
    assert_min_items(&doc, "SharedSource.files", files, 1);
    assert_array_items(&doc, "SharedSource.files", files, "SubmissionFile");
    assert!(!contains_property_key(source, "scope"));

    assert_closed_object(
        &doc,
        "RunManifest",
        &["run_id", "mode"],
        &["candidate_policy"],
        &["languages", "shared_sources"],
        &[],
    );
    let manifest = schema(&doc, "RunManifest");
    assert_refs(prop(manifest, "run_id"), "RunManifest.run_id", &["Id"]);
    assert_refs(prop(manifest, "mode"), "RunManifest.mode", &["Mode"]);
    assert_refs(
        prop(manifest, "candidate_policy"),
        "RunManifest.candidate_policy",
        &["CandidatePolicy"],
    );
    assert_array_items_non_empty_string(
        &doc,
        "RunManifest.languages",
        prop(manifest, "languages"),
    );
    assert_array_items(
        &doc,
        "RunManifest.shared_sources",
        prop(manifest, "shared_sources"),
        "SharedSource",
    );
    for removed in [
        "schema_version",
        "policy_version",
        "cohort_id",
        "assignment_id",
        "scope",
        "permitted_collaboration",
    ] {
        assert!(
            !contains_property_key(manifest, removed),
            "RunManifest must not declare {removed}"
        );
    }

    assert_closed_object(
        &doc,
        "RunCreateRequest",
        &["manifest", "submissions"],
        &[],
        &[],
        &[],
    );
    let create = schema(&doc, "RunCreateRequest");
    assert_refs(
        prop(create, "manifest"),
        "RunCreateRequest.manifest",
        &["RunManifest"],
    );
    let submissions = prop(create, "submissions");
    assert_min_items(&doc, "RunCreateRequest.submissions", submissions, 1);
    assert_array_items(
        &doc,
        "RunCreateRequest.submissions",
        submissions,
        "SubmissionInput",
    );

    assert_closed_object(&doc, "RunAccepted", &["run_id", "status"], &[], &[], &[]);
    let accepted = schema(&doc, "RunAccepted");
    assert_refs(prop(accepted, "run_id"), "RunAccepted.run_id", &["Id"]);
    assert_enum_values(
        &doc,
        "RunAccepted.status",
        prop(accepted, "status"),
        &["accepted"],
    );

    assert_closed_object(
        &doc,
        "AnalysisContextProvenance",
        &["version", "sha256"],
        &[],
        &[],
        &[],
    );
    let context = schema(&doc, "AnalysisContextProvenance");
    assert_refs(
        prop(context, "version"),
        "AnalysisContextProvenance.version",
        &["Id"],
    );
    assert_refs(
        prop(context, "sha256"),
        "AnalysisContextProvenance.sha256",
        &["Sha256"],
    );

    assert_closed_object(
        &doc,
        "LoadedArtifact",
        &["role", "artifact_id", "artifact_sha256", "version"],
        &[],
        &[],
        &[],
    );
    let artifact = schema(&doc, "LoadedArtifact");
    assert_enum_values(
        &doc,
        "LoadedArtifact.role",
        prop(artifact, "role"),
        &["encoder", "scorer", "calibration", "threshold"],
    );
    assert_refs(
        prop(artifact, "artifact_id"),
        "LoadedArtifact.artifact_id",
        &["Id"],
    );
    assert_refs(
        prop(artifact, "artifact_sha256"),
        "LoadedArtifact.artifact_sha256",
        &["Sha256"],
    );
    assert_refs(
        prop(artifact, "version"),
        "LoadedArtifact.version",
        &["Id"],
    );

    assert_closed_object(
        &doc,
        "ReplayProvenance",
        &["context", "artifacts", "replay_provenance_sha256"],
        &["runtime"],
        &[],
        &[],
    );
    let replay = schema(&doc, "ReplayProvenance");
    assert_refs(
        prop(replay, "context"),
        "ReplayProvenance.context",
        &["AnalysisContextProvenance"],
    );
    assert_array_items(
        &doc,
        "ReplayProvenance.artifacts",
        prop(replay, "artifacts"),
        "LoadedArtifact",
    );
    assert_refs(
        prop(replay, "replay_provenance_sha256"),
        "ReplayProvenance.replay_provenance_sha256",
        &["Sha256"],
    );
    assert_refs(
        prop(replay, "runtime"),
        "ReplayProvenance.runtime",
        &["Id"],
    );

    assert_closed_object(
        &doc,
        "VersionManifest",
        &[
            "input_snapshot_sha256",
            "pipeline_version",
            "normalization_versions",
            "chunking_version",
            "candidate_index_parameters",
            "encoder_artifact_id",
            "encoder_artifact_sha256",
            "tokenizer_revision",
            "threshold_policy_version",
            "configuration_version",
            "random_seed",
            "runtime_version",
            "handoff_version",
        ],
        &["candidate_index_version", "calibration_version", "replay_provenance"],
        &[],
        &[],
    );
    let versions = schema(&doc, "VersionManifest");
    assert_refs(
        prop(versions, "input_snapshot_sha256"),
        "VersionManifest.input_snapshot_sha256",
        &["Sha256"],
    );
    assert_refs(
        prop(versions, "pipeline_version"),
        "VersionManifest.pipeline_version",
        &["Id"],
    );
    let normalization = prop(versions, "normalization_versions");
    assert_min_items(
        &doc,
        "VersionManifest.normalization_versions",
        normalization,
        1,
    );
    assert_array_items(
        &doc,
        "VersionManifest.normalization_versions",
        normalization,
        "Id",
    );
    assert_refs(
        prop(versions, "chunking_version"),
        "VersionManifest.chunking_version",
        &["Id"],
    );
    assert_refs(
        prop(versions, "candidate_index_version"),
        "VersionManifest.candidate_index_version",
        &["Id"],
    );
    assert_refs(
        prop(versions, "candidate_index_parameters"),
        "VersionManifest.candidate_index_parameters",
        &["ScalarMap"],
    );
    assert_refs(
        prop(versions, "encoder_artifact_id"),
        "VersionManifest.encoder_artifact_id",
        &["Id"],
    );
    assert_refs(
        prop(versions, "encoder_artifact_sha256"),
        "VersionManifest.encoder_artifact_sha256",
        &["Sha256"],
    );
    assert_refs(
        prop(versions, "tokenizer_revision"),
        "VersionManifest.tokenizer_revision",
        &["Id"],
    );
    assert_refs(
        prop(versions, "calibration_version"),
        "VersionManifest.calibration_version",
        &["Id"],
    );
    assert_refs(
        prop(versions, "threshold_policy_version"),
        "VersionManifest.threshold_policy_version",
        &["Id"],
    );
    assert_refs(
        prop(versions, "configuration_version"),
        "VersionManifest.configuration_version",
        &["Id"],
    );
    assert_type(
        &doc,
        "VersionManifest.random_seed",
        prop(versions, "random_seed"),
        "integer",
    );
    assert_refs(
        prop(versions, "runtime_version"),
        "VersionManifest.runtime_version",
        &["Id"],
    );
    assert_refs(
        prop(versions, "handoff_version"),
        "VersionManifest.handoff_version",
        &["Id"],
    );
    assert_refs(
        prop(versions, "replay_provenance"),
        "VersionManifest.replay_provenance",
        &["ReplayProvenance"],
    );
    for removed in ["encoder", "tokenizer", "threshold_version", "runtime_environment"] {
        assert!(
            !contains_property_key(versions, removed),
            "VersionManifest must not declare nested legacy field {removed}"
        );
    }
}

#[test]
fn run_detail_schema_models_pending_and_failure_states() {
    let doc = document();
    assert_closed_object(
        &doc,
        "RunDetail",
        &[
            "run_id",
            "state",
            "manifest",
            "exclusions",
            "versions",
            "created_at",
            "updated_at",
        ],
        &["coverage"],
        &[],
        &["failure"],
    );
    let detail = schema(&doc, "RunDetail");
    assert_refs(prop(detail, "run_id"), "RunDetail.run_id", &["Id"]);
    assert_enum_values(
        &doc,
        "RunDetail.state",
        prop(detail, "state"),
        &["accepted", "running", "completed", "failed"],
    );
    assert_refs(
        prop(detail, "manifest"),
        "RunDetail.manifest",
        &["ManifestSummary"],
    );
    assert_refs(
        prop(detail, "coverage"),
        "RunDetail.coverage",
        &["CoverageLedger"],
    );
    assert_refs(
        prop(detail, "exclusions"),
        "RunDetail.exclusions",
        &["ExclusionLedger"],
    );
    assert_refs(
        prop(detail, "versions"),
        "RunDetail.versions",
        &["VersionManifest"],
    );
    assert_refs(
        prop(detail, "failure"),
        "RunDetail.failure",
        &["ErrorResponse"],
    );
    assert_refs(
        prop(detail, "created_at"),
        "RunDetail.created_at",
        &["Timestamp"],
    );
    assert_refs(
        prop(detail, "updated_at"),
        "RunDetail.updated_at",
        &["Timestamp"],
    );
}

#[test]
fn account_dto_schemas_match_contract() {
    let doc = document();

    assert_closed_object(
        &doc,
        "User",
        &["user_id", "username", "role", "enabled"],
        &[],
        &[],
        &[],
    );
    let user = schema(&doc, "User");
    assert_refs(prop(user, "user_id"), "User.user_id", &["Id"]);
    assert_type(&doc, "User.username", prop(user, "username"), "string");
    assert_enum_values(
        &doc,
        "User.role",
        prop(user, "role"),
        &["admin", "member"],
    );
    assert_type(&doc, "User.enabled", prop(user, "enabled"), "boolean");
    for forbidden in [
        "password",
        "password_hash",
        "token",
        "token_digest",
        "session",
        "created_at",
    ] {
        assert!(
            !contains_property_key(user, forbidden),
            "User must not expose {forbidden}"
        );
    }

    assert_closed_object(
        &doc,
        "LoginRequest",
        &["username", "password"],
        &[],
        &[],
        &[],
    );
    let login_request = schema(&doc, "LoginRequest");
    assert_type(
        &doc,
        "LoginRequest.username",
        prop(login_request, "username"),
        "string",
    );
    assert_type(
        &doc,
        "LoginRequest.password",
        prop(login_request, "password"),
        "string",
    );

    assert_closed_object(
        &doc,
        "LoginResponse",
        &["access_token", "expires_in", "user"],
        &[],
        &[],
        &[],
    );
    let login_response = schema(&doc, "LoginResponse");
    assert_type(
        &doc,
        "LoginResponse.access_token",
        prop(login_response, "access_token"),
        "string",
    );
    assert_type(
        &doc,
        "LoginResponse.expires_in",
        prop(login_response, "expires_in"),
        "integer",
    );
    assert_refs(
        prop(login_response, "user"),
        "LoginResponse.user",
        &["User"],
    );
    for forbidden in ["expires_at", "session_id", "token_digest"] {
        assert!(
            !contains_property_key(login_response, forbidden),
            "LoginResponse must not expose {forbidden}"
        );
    }

    assert_closed_object(
        &doc,
        "ChangePasswordRequest",
        &["current_password", "new_password"],
        &[],
        &[],
        &[],
    );
    let change_password = schema(&doc, "ChangePasswordRequest");
    assert_type(
        &doc,
        "ChangePasswordRequest.current_password",
        prop(change_password, "current_password"),
        "string",
    );
    assert_type(
        &doc,
        "ChangePasswordRequest.new_password",
        prop(change_password, "new_password"),
        "string",
    );

    assert_closed_object(
        &doc,
        "UserCreateRequest",
        &["username", "password", "role"],
        &[],
        &[],
        &[],
    );
    let create_request = schema(&doc, "UserCreateRequest");
    assert_type(
        &doc,
        "UserCreateRequest.username",
        prop(create_request, "username"),
        "string",
    );
    assert_type(
        &doc,
        "UserCreateRequest.password",
        prop(create_request, "password"),
        "string",
    );
    assert_enum_values(
        &doc,
        "UserCreateRequest.role",
        prop(create_request, "role"),
        &["admin", "member"],
    );

    assert_closed_object(
        &doc,
        "UserUpdateRequest",
        &[],
        &[],
        &["role", "enabled"],
        &[],
    );
    let update_request = schema(&doc, "UserUpdateRequest");
    assert_enum_values(
        &doc,
        "UserUpdateRequest.role",
        prop(update_request, "role"),
        &["admin", "member"],
    );
    assert_type(
        &doc,
        "UserUpdateRequest.enabled",
        prop(update_request, "enabled"),
        "boolean",
    );

    assert_closed_object(&doc, "UserListResponse", &["users"], &[], &[], &[]);
    let list_response = schema(&doc, "UserListResponse");
    assert_array_items(
        &doc,
        "UserListResponse.users",
        prop(list_response, "users"),
        "User",
    );

    assert_closed_object(
        &doc,
        "ResetPasswordRequest",
        &["new_password"],
        &[],
        &[],
        &[],
    );
    assert_type(
        &doc,
        "ResetPasswordRequest.new_password",
        prop(schema(&doc, "ResetPasswordRequest"), "new_password"),
        "string",
    );
}
