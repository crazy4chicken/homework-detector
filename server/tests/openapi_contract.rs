use std::collections::BTreeSet;

use serde_json::Value;

const OPERATIONS: &[(&str, &str, &str, &str, bool)] = &[
    ("/api/v1/health", "get", "getHealth", "live", false),
    ("/api/v1/openapi.json", "get", "getOpenApiDocument", "live", false),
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
    "HealthResponse",
    "OpenApiDocument",
    "ErrorResponse",
    "ScalarMap",
    "ComparisonScope",
    "RegistryScope",
    "SubmissionFile",
    "SubmissionInput",
    "CandidateIndexSpec",
    "CandidatePolicy",
    "SharedSource",
    "PermittedCollaboration",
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
    "EncoderVersion",
    "TokenizerVersion",
    "NormalizationVersion",
    "ChunkingVersion",
    "CalibrationVersion",
    "ThresholdVersion",
    "RuntimeEnvironment",
    "VersionManifest",
    "SupportScope",
    "RiskAssessment",
    "CalibratedRiskAssessment",
    "UncalibratedRiskAssessment",
    "FullyExplainedRiskAssessment",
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
];

const HELPER_SCHEMAS: &[&str] = &[
    "ErrorDetail",
    "FieldError",
    "Limit",
    "NonEmptyString",
    "NullValue",
    "TrueValue",
    "MediaType",
    "SharedSourceProvenance",
    "CandidateSignal",
    "CopyingPositiveTarget",
    "CalibratedStatus",
    "UncalibratedStatus",
    "FullyExplainedStatus",
    "RiskPriorityBand",
    "FullyExplainedPriorityBand",
    "BaselineKind",
    "ExplanationFlag",
    "EvidenceSide",
    "LocationStatus",
    "BoilerplateAnnotation",
    "ReviewStatus",
    "RunState",
    "RunAcceptedStatus",
    "PairOrderingBy",
    "PairOrderingTieBreaker",
    "CoverageInclusionEndpoint",
    "CoverageEnumerationStatus",
    "CandidateRecallStatus",
    "PairPageOrdering",
    "CoverageEnumeration",
    "CoverageEnumerationQuery",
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
    for key in ["anyOf", "oneOf"] {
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

fn assert_enum_values(doc: &Value, label: &str, node: &Value, expected: &[&str]) {
    let resolved = resolve(doc, node);
    assert!(
        has_type(doc, node, "string"),
        "{label} must be a string enum: {resolved}"
    );
    let actual: BTreeSet<String> = resolved
        .get("enum")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("{label} is missing enum values: {resolved}"))
        .iter()
        .map(|value| {
            value
                .as_str()
                .expect("string enum values must be strings")
                .to_owned()
        })
        .collect();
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
            ["anyOf", "oneOf"].iter().find_map(|key| {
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
    let mut refs = BTreeSet::new();
    collect_refs(items, &mut refs);
    if !refs.is_empty() {
        assert_eq!(
            refs,
            BTreeSet::from(["#/components/schemas/NonEmptyString".to_owned()]),
            "{label} items must reference NonEmptyString"
        );
        return;
    }
    assert_type(doc, &format!("{label} items"), items, "string");
    assert_string_bound(doc, &format!("{label} items"), items, "minLength", 1.0);
}

fn assert_null_only(doc: &Value, label: &str, node: &Value) {
    let resolved = resolve(doc, node);
    assert_eq!(
        schema_types(resolved),
        vec!["null".to_owned()],
        "{label} must be null-only: {resolved}"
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

fn assert_string_bound(doc: &Value, label: &str, node: &Value, key: &str, expected: f64) {
    let resolved = resolve(doc, node);
    let actual = resolved
        .get(key)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("{label} is missing {key}: {resolved}"));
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

fn operation<'a>(doc: &'a Value, path: &str, method: &str) -> &'a Value {
    doc.get("paths")
        .and_then(|paths| paths.get(path))
        .and_then(|item| item.get(method))
        .unwrap_or_else(|| panic!("missing operation {method} {path}"))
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
    assert!(!info
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty());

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

    let mut seen_ids = BTreeSet::new();
    for &(path, method, operation_id, availability, authenticated) in OPERATIONS {
        let item = paths
            .get(path)
            .unwrap_or_else(|| panic!("missing path {path}"));
        let methods: BTreeSet<String> = item
            .as_object()
            .unwrap_or_else(|| panic!("path item for {path} must be an object"))
            .keys()
            .filter(|key| key.as_str() != "parameters")
            .cloned()
            .collect();
        assert_eq!(
            methods,
            BTreeSet::from([method.to_owned()]),
            "path {path} must declare only {method}"
        );
        let op = item
            .get(method)
            .unwrap_or_else(|| panic!("missing {method} {path}"));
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
    assert_eq!((live_count, contract_only_count), (2, 6));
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

    let create_run = operation(&doc, "/api/v1/runs", "post");
    assert_no_parameters(create_run);
    assert_request_body(create_run, "RunCreateRequest");
    assert_response_statuses(
        create_run,
        &["202", "400", "401", "403", "409", "422", "500"],
    );
    assert_response_schema_ref(create_run, "202", "RunAccepted");
    assert_header_string(&doc, create_run, "202", "Location", "createRun");
    for status in ["400", "401", "403", "409", "422", "500"] {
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
    assert_response_statuses(get_run, &["200", "401", "403", "404", "500"]);
    assert_response_schema_ref(get_run, "200", "RunDetail");
    for status in ["401", "403", "404", "500"] {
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
    assert_response_statuses(coverage, &["200", "401", "403", "404", "500"]);
    assert_response_schema_ref(coverage, "200", "CoverageLedger");
    for status in ["401", "403", "404", "500"] {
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
        BTreeSet::from([
            "run_id",
            "view",
            "status",
            "submission_id",
            "cursor",
            "limit"
        ])
    );
    assert_parameter(pairs, "run_id", "path", true, Some("Id"));
    assert_parameter(pairs, "view", "query", false, Some("View"));
    assert_parameter(pairs, "status", "query", false, Some("PairStatus"));
    assert_parameter(pairs, "submission_id", "query", false, Some("Id"));
    assert_parameter(pairs, "cursor", "query", false, Some("Id"));
    assert_parameter(pairs, "limit", "query", false, None);
    let limit_schema = parameter(pairs, "limit")
        .get("schema")
        .expect("limit schema");
    assert_type(&doc, "limit schema", limit_schema, "integer");
    assert_string_bound(&doc, "limit schema", limit_schema, "minimum", 1.0);
    assert_string_bound(&doc, "limit schema", limit_schema, "maximum", 200.0);
    assert_eq!(
        resolve(&doc, limit_schema).get("default").and_then(Value::as_f64),
        Some(50.0)
    );
    assert_response_statuses(pairs, &["200", "400", "401", "403", "404", "500"]);
    assert_response_schema_ref(pairs, "200", "PairPage");
    for status in ["400", "401", "403", "404", "500"] {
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
    assert_response_statuses(pair, &["200", "401", "403", "404", "500"]);
    assert_response_schema_ref(pair, "200", "PairDetail");
    for status in ["401", "403", "404", "500"] {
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
        &["201", "400", "401", "403", "404", "422", "500"],
    );
    assert_response_schema_ref(review, "201", "PairReview");
    for status in ["400", "401", "403", "404", "422", "500"] {
        assert_error_response(&doc, review, status, "createPairReview", status == "401");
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
            "unexpected component schema outside the scaffold contract: {name}"
        );
    }
    for future in [
        "ErrorDiagnostic",
        "AnalysisContextProvenance",
        "LoadedArtifact",
        "ReplayProvenance",
    ] {
        assert!(
            !actual.contains(future),
            "future protocol-delta schema {future} must not be emitted in the current scaffold"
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
    assert!(
        has_type(doc, node, "array"),
        "{label} must be an array schema: {node}"
    );
    let resolved = resolve(doc, node);
    let items = resolved
        .get("items")
        .or_else(|| {
            ["anyOf", "oneOf"].iter().find_map(|key| {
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
        .unwrap_or_else(|| panic!("{label} array is missing items"));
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
    assert_string_bound(&doc, "UncertaintyInterval.level", level, "exclusiveMinimum", 0.0);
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
    let additional_types: BTreeSet<String> = schema_types(additional).into_iter().collect();
    assert_eq!(
        additional_types,
        BTreeSet::from([
            "string".to_owned(),
            "number".to_owned(),
            "integer".to_owned(),
            "boolean".to_owned()
        ])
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
        paths.get("additionalProperties").map_or(false, |value| value.is_object()),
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
        &["field_errors"],
        &[],
    );
    let error = resolve(&doc, error_node);
    assert!(
        !error
            .get("properties")
            .and_then(Value::as_object)
            .map_or(false, |properties| properties.contains_key("diagnostic")),
        "current scaffold ErrorResponse must not declare diagnostic"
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
    let field_error_schema = match field_error_items.get("$ref").and_then(Value::as_str) {
        Some("#/components/schemas/FieldError") => schema(&doc, "FieldError"),
        None => field_error_items,
        Some(other) => panic!("unexpected field_errors item $ref: {other}"),
    };
    assert_closed_object_node(
        &doc,
        "FieldError",
        field_error_schema,
        &["field", "code"],
        &[],
        &["message"],
        &[],
    );
    let field_error = resolve(&doc, field_error_schema);
    assert_refs(prop(field_error, "field"), "FieldError.field", &["Id"]);
    assert_refs(prop(field_error, "code"), "FieldError.code", &["Code"]);
    let field_message = prop(field_error, "message");
    assert_type(&doc, "FieldError.message", field_message, "string");
    assert_string_bound(&doc, "FieldError.message", field_message, "maxLength", 256.0);
}

#[test]
fn risk_assessment_schemas_enforce_variant_constraints() {
    let doc = document();

    assert_closed_object(
        &doc,
        "SupportScope",
        &[
            "in_domain",
            "support_count",
            "modality",
            "language",
            "length_regime",
            "cohort_size_regime",
            "assignment_family",
        ],
        &[],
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
    for field in [
        "modality",
        "language",
        "length_regime",
        "cohort_size_regime",
        "assignment_family",
    ] {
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
    assert_eq!(
        mapping.get("fully_explained").and_then(Value::as_str),
        Some("#/components/schemas/FullyExplainedRiskAssessment")
    );
    assert_eq!(mapping.len(), 3);
    let branches = risk
        .get("oneOf")
        .or_else(|| risk.get("anyOf"))
        .and_then(Value::as_array)
        .expect("RiskAssessment must have oneOf/anyOf variants");
    assert_eq!(branches.len(), 3);
    assert_refs(
        risk,
        "RiskAssessment",
        &[
            "CalibratedRiskAssessment",
            "UncalibratedRiskAssessment",
            "FullyExplainedRiskAssessment",
        ],
    );

    assert_closed_object(
        &doc,
        "CalibratedRiskAssessment",
        &[
            "status",
            "ordinal_score",
            "review_priority_band",
            "calibration_version",
            "threshold_version",
            "copying_positive_likelihood",
            "uncertainty",
            "target",
            "reference_population",
            "base_rate",
            "support_scope",
            "caveats",
        ],
        &[],
        &[],
        &[],
    );
    let calibrated = schema(&doc, "CalibratedRiskAssessment");
    assert_enum_values(
        &doc,
        "CalibratedRiskAssessment.status",
        prop(calibrated, "status"),
        &["calibrated"],
    );
    for field in [
        "ordinal_score",
        "copying_positive_likelihood",
        "base_rate",
    ] {
        assert_refs(
            prop(calibrated, field),
            &format!("CalibratedRiskAssessment.{field}"),
            &["Unit"],
        );
    }
    assert_enum_values(
        &doc,
        "CalibratedRiskAssessment.review_priority_band",
        prop(calibrated, "review_priority_band"),
        &["high", "medium", "low"],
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
    let calibrated_scope = prop(calibrated, "support_scope");
    assert_refs(
        calibrated_scope,
        "CalibratedRiskAssessment.support_scope",
        &["SupportScope"],
    );
    let calibrated_all_of = calibrated_scope
        .get("allOf")
        .and_then(Value::as_array)
        .expect("calibrated support_scope must inline contextual constraints");
    assert_eq!(calibrated_all_of.len(), 2);
    assert_eq!(
        calibrated_all_of[0].get("$ref").and_then(Value::as_str),
        Some("#/components/schemas/SupportScope")
    );
    let calibrated_constraint = &calibrated_all_of[1];
    assert_true_only(
        &doc,
        "CalibratedRiskAssessment.support_scope.in_domain constraint",
        prop(calibrated_constraint, "in_domain"),
    );
    let calibrated_support_count = prop(calibrated_constraint, "support_count");
    assert_type(
        &doc,
        "CalibratedRiskAssessment.support_scope.support_count constraint",
        calibrated_support_count,
        "integer",
    );
    assert_string_bound(
        &doc,
        "CalibratedRiskAssessment.support_scope.support_count constraint",
        calibrated_support_count,
        "minimum",
        1.0,
    );
    assert_string_array(&doc, "CalibratedRiskAssessment.caveats", prop(calibrated, "caveats"));

    assert_closed_object(
        &doc,
        "UncalibratedRiskAssessment",
        &[
            "status",
            "ordinal_score",
            "review_priority_band",
            "calibration_version",
            "threshold_version",
            "support_scope",
            "caveats",
        ],
        &[
            "copying_positive_likelihood",
            "uncertainty",
            "target",
            "reference_population",
            "base_rate",
        ],
        &[],
        &[],
    );
    let uncalibrated = schema(&doc, "UncalibratedRiskAssessment");
    assert_enum_values(
        &doc,
        "UncalibratedRiskAssessment.status",
        prop(uncalibrated, "status"),
        &["uncalibrated"],
    );
    assert_refs(
        prop(uncalibrated, "ordinal_score"),
        "UncalibratedRiskAssessment.ordinal_score",
        &["Unit"],
    );
    assert_enum_values(
        &doc,
        "UncalibratedRiskAssessment.review_priority_band",
        prop(uncalibrated, "review_priority_band"),
        &["high", "medium", "low"],
    );
    for field in [
        "copying_positive_likelihood",
        "uncertainty",
        "target",
        "reference_population",
        "base_rate",
    ] {
        assert_null_only(
            &doc,
            &format!("UncalibratedRiskAssessment.{field}"),
            prop(uncalibrated, field),
        );
    }
    let uncalibrated_scope = prop(uncalibrated, "support_scope");
    assert_refs(
        uncalibrated_scope,
        "UncalibratedRiskAssessment.support_scope",
        &["SupportScope"],
    );
    let uncalibrated_all_of = uncalibrated_scope
        .get("allOf")
        .and_then(Value::as_array)
        .expect("uncalibrated support_scope must inline contextual constraints");
    assert_eq!(uncalibrated_all_of.len(), 2);
    assert_eq!(
        uncalibrated_all_of[0].get("$ref").and_then(Value::as_str),
        Some("#/components/schemas/SupportScope")
    );
    let uncalibrated_any_of = uncalibrated_all_of[1]
        .get("anyOf")
        .and_then(Value::as_array)
        .expect("uncalibrated support constraint must use anyOf");
    assert_eq!(uncalibrated_any_of.len(), 2);
    let out_of_domain_branch = uncalibrated_any_of
        .iter()
        .find(|branch| {
            branch
                .get("properties")
                .and_then(Value::as_object)
                .map_or(false, |properties| properties.contains_key("in_domain"))
        })
        .expect("uncalibrated support constraint must include out-of-domain branch");
    let zero_support_branch = uncalibrated_any_of
        .iter()
        .find(|branch| {
            branch
                .get("properties")
                .and_then(Value::as_object)
                .map_or(false, |properties| properties.contains_key("support_count"))
        })
        .expect("uncalibrated support constraint must include zero-support branch");
    let out_of_domain = prop(out_of_domain_branch, "in_domain");
    assert_type(
        &doc,
        "UncalibratedRiskAssessment.support_scope.in_domain constraint",
        out_of_domain,
        "boolean",
    );
    assert_eq!(
        resolve(&doc, out_of_domain).get("enum"),
        Some(&serde_json::json!([false])),
        "uncalibrated support constraint must allow in_domain only false"
    );
    let zero_support = prop(zero_support_branch, "support_count");
    assert_type(
        &doc,
        "UncalibratedRiskAssessment.support_scope.support_count constraint",
        zero_support,
        "integer",
    );
    assert_eq!(
        resolve(&doc, zero_support).get("enum"),
        Some(&serde_json::json!([0])),
        "uncalibrated support constraint must allow support_count only 0"
    );
    let caveats = prop(uncalibrated, "caveats");
    assert_min_items(&doc, "UncalibratedRiskAssessment.caveats", caveats, 1);
    assert_string_array(&doc, "UncalibratedRiskAssessment.caveats", caveats);

    assert_closed_object(
        &doc,
        "FullyExplainedRiskAssessment",
        &[
            "status",
            "review_priority_band",
            "calibration_version",
            "threshold_version",
            "caveats",
        ],
        &[
            "ordinal_score",
            "copying_positive_likelihood",
            "uncertainty",
            "target",
            "reference_population",
            "base_rate",
            "support_scope",
        ],
        &[],
        &[],
    );
    let explained = schema(&doc, "FullyExplainedRiskAssessment");
    assert_enum_values(
        &doc,
        "FullyExplainedRiskAssessment.status",
        prop(explained, "status"),
        &["fully_explained"],
    );
    assert_null_only(
        &doc,
        "FullyExplainedRiskAssessment.ordinal_score",
        prop(explained, "ordinal_score"),
    );
    assert_enum_values(
        &doc,
        "FullyExplainedRiskAssessment.review_priority_band",
        prop(explained, "review_priority_band"),
        &["explained"],
    );
    for field in [
        "copying_positive_likelihood",
        "uncertainty",
        "target",
        "reference_population",
        "base_rate",
    ] {
        assert_null_only(
            &doc,
            &format!("FullyExplainedRiskAssessment.{field}"),
            prop(explained, field),
        );
    }
    assert_refs(
        prop(explained, "support_scope"),
        "FullyExplainedRiskAssessment.support_scope",
        &["SupportScope"],
    );
    let caveats = prop(explained, "caveats");
    assert_min_items(&doc, "FullyExplainedRiskAssessment.caveats", caveats, 1);
    assert_string_array(&doc, "FullyExplainedRiskAssessment.caveats", caveats);

    assert_closed_object(
        &doc,
        "RawSimilarity",
        &[
            "overall",
            "localized_strength",
            "matched_coverage_left",
            "matched_coverage_right",
            "measure_version",
        ],
        &[],
        &[],
        &[],
    );
    let raw = schema(&doc, "RawSimilarity");
    for field in [
        "overall",
        "localized_strength",
        "matched_coverage_left",
        "matched_coverage_right",
    ] {
        assert_refs(prop(raw, field), &format!("RawSimilarity.{field}"), &["Unit"]);
    }
    assert_refs(
        prop(raw, "measure_version"),
        "RawSimilarity.measure_version",
        &["Id"],
    );

    assert_closed_object(
        &doc,
        "CohortRelative",
        &[
            "baseline_id",
            "baseline_kind",
            "small_cohort_caveat",
            "contaminated_fallback",
            "caveats",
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
    assert_string_array(&doc, "CohortRelative.caveats", prop(relative, "caveats"));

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
            "template_or_starter",
            "common_library",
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
fn calibrated_risk_assessment_rejects_invalid_support_scope() {
    let valid = serde_json::json!({
        "status": "calibrated",
        "ordinal_score": 0.5,
        "review_priority_band": "high",
        "calibration_version": "cal-v1",
        "threshold_version": "threshold-v1",
        "copying_positive_likelihood": 0.8,
        "uncertainty": {"lower": 0.5, "upper": 0.95, "level": 0.9},
        "target": "copying_positive",
        "reference_population": "reference-v1",
        "base_rate": 0.1,
        "support_scope": {
            "in_domain": true,
            "support_count": 1,
            "modality": "text",
            "language": "en",
            "length_regime": "medium",
            "cohort_size_regime": "medium",
            "assignment_family": "essay"
        },
        "caveats": ["calibrated on reference population"]
    });

    let parsed: homework_server::dto::CalibratedRiskAssessment =
        serde_json::from_value(valid.clone()).expect("valid calibrated assessment must deserialize");
    assert_eq!(parsed.support_scope.support_count, 1);
    assert!(serde_json::to_value(&parsed).is_ok());

    let mut serialized_out_of_domain = parsed.clone();
    serialized_out_of_domain.support_scope.in_domain = false;
    assert!(
        serde_json::to_value(&serialized_out_of_domain).is_err(),
        "calibrated risk serialization must reject support_scope.in_domain = false"
    );
    let mut serialized_zero_support = parsed.clone();
    serialized_zero_support.support_scope.support_count = 0;
    assert!(
        serde_json::to_value(&serialized_zero_support).is_err(),
        "calibrated risk serialization must reject support_scope.support_count = 0"
    );

    let mut out_of_domain = valid.clone();
    out_of_domain["support_scope"]["in_domain"] = serde_json::json!(false);
    assert!(
        serde_json::from_value::<homework_server::dto::CalibratedRiskAssessment>(out_of_domain)
            .is_err(),
        "calibrated risk must reject support_scope.in_domain = false"
    );

    let mut zero_support = valid;
    zero_support["support_scope"]["support_count"] = serde_json::json!(0);
    assert!(
        serde_json::from_value::<homework_server::dto::CalibratedRiskAssessment>(zero_support)
            .is_err(),
        "calibrated risk must reject support_scope.support_count = 0"
    );
}

#[test]
fn uncalibrated_risk_assessment_enforces_support_scope() {
    let valid = serde_json::json!({
        "status": "uncalibrated",
        "ordinal_score": 0.5,
        "review_priority_band": "medium",
        "calibration_version": "cal-v1",
        "threshold_version": "threshold-v1",
        "copying_positive_likelihood": null,
        "uncertainty": null,
        "target": null,
        "reference_population": null,
        "base_rate": null,
        "support_scope": {
            "in_domain": true,
            "support_count": 0,
            "modality": "text",
            "language": "en",
            "length_regime": "medium",
            "cohort_size_regime": "medium",
            "assignment_family": "essay"
        },
        "caveats": ["no positive calibration support"]
    });

    let parsed: homework_server::dto::UncalibratedRiskAssessment =
        serde_json::from_value(valid.clone()).expect("valid uncalibrated assessment must deserialize");
    assert!(serde_json::to_value(&parsed).is_ok());

    let mut out_of_domain = valid.clone();
    out_of_domain["support_scope"]["in_domain"] = serde_json::json!(false);
    out_of_domain["support_scope"]["support_count"] = serde_json::json!(5);
    assert!(
        serde_json::from_value::<homework_server::dto::UncalibratedRiskAssessment>(out_of_domain)
            .is_ok(),
        "uncalibrated risk must accept out-of-domain support with positive count"
    );

    let mut invalid = valid;
    invalid["support_scope"]["support_count"] = serde_json::json!(1);
    assert!(
        serde_json::from_value::<homework_server::dto::UncalibratedRiskAssessment>(invalid)
            .is_err(),
        "uncalibrated risk must reject in-domain positive support"
    );

    let mut serialized_invalid = parsed;
    serialized_invalid.support_scope.support_count = 1;
    assert!(
        serde_json::to_value(&serialized_invalid).is_err(),
        "uncalibrated risk serialization must reject in-domain positive support"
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
        &["status", "method_version", "blind_spots"],
        &["estimate", "uncertainty"],
        &[],
        &[],
    );
    let recall = schema(&doc, "CandidateRecall");
    assert_enum_values(
        &doc,
        "CandidateRecall.status",
        prop(recall, "status"),
        &["not_applicable", "estimated", "unknown"],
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
            "scope",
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
    assert_refs(
        prop(ledger, "scope"),
        "CoverageLedger.scope",
        &["ComparisonScope"],
    );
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
}

#[test]
fn evidence_and_response_boundary_constraints() {
    let doc = document();

    let evidence_span_required = [
        "side",
        "file_id",
        "content_sha256",
        "start_byte",
        "end_byte",
        "byte_length",
        "excerpt_sha256",
        "excerpt_length",
        "location_status",
        "view_id",
        "chunk_id",
    ];
    let evidence_span_nullable = ["line_start", "column_start", "line_end", "column_end"];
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
    assert!(
        !contains_property_key(span, "provenance"),
        "current scaffold EvidenceSpan must not emit future provenance"
    );

    assert_closed_object(
        &doc,
        "EvidenceMatch",
        &[
            "evidence_id",
            "left",
            "right",
            "match_strength",
            "boilerplate_annotation",
            "is_top_evidence",
        ],
        &["cited_registry_id"],
        &[],
        &[],
    );
    let evidence_match = schema(&doc, "EvidenceMatch");
    assert_refs(prop(evidence_match, "left"), "EvidenceMatch.left", &["EvidenceSpan"]);
    assert_refs(
        prop(evidence_match, "right"),
        "EvidenceMatch.right",
        &["EvidenceSpan"],
    );
    assert_refs(
        prop(evidence_match, "match_strength"),
        "EvidenceMatch.match_strength",
        &["Unit"],
    );
    assert_enum_values(
        &doc,
        "EvidenceMatch.boilerplate_annotation",
        prop(evidence_match, "boilerplate_annotation"),
        &[
            "none",
            "shared_source",
            "template_or_starter",
            "common_library",
            "boilerplate",
        ],
    );
    assert_type(
        &doc,
        "EvidenceMatch.is_top_evidence",
        prop(evidence_match, "is_top_evidence"),
        "boolean",
    );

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
    let excerpt = prop(verified, "excerpt_base64");
    assert_type(&doc, "VerifiedEvidenceSpan.excerpt_base64", excerpt, "string");
    assert_string_bound(
        &doc,
        "VerifiedEvidenceSpan.excerpt_base64",
        excerpt,
        "minLength",
        1.0,
    );
    assert!(
        !contains_property_key(verified, "provenance"),
        "current scaffold VerifiedEvidenceSpan must not emit future provenance"
    );

    assert_closed_object(
        &doc,
        "VerifiedEvidenceMatch",
        &[
            "evidence_id",
            "left",
            "right",
            "match_strength",
            "boilerplate_annotation",
            "is_top_evidence",
        ],
        &["cited_registry_id"],
        &[],
        &[],
    );
    let verified_match = schema(&doc, "VerifiedEvidenceMatch");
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
    assert_refs(
        prop(verified_match, "match_strength"),
        "VerifiedEvidenceMatch.match_strength",
        &["Unit"],
    );

    let pair_record_fields = [
        "pair_id",
        "left_submission_id",
        "right_submission_id",
        "scope",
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
    assert_refs(prop(record, "scope"), "PairRecord.scope", &["ComparisonScope"]);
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

    assert_closed_object(
        &doc,
        "PairDetail",
        &[
            "pair_id",
            "left_submission_id",
            "right_submission_id",
            "scope",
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
    for name in REQUIRED_SCHEMAS.iter().chain(HELPER_SCHEMAS).copied() {
        let Some(node) = doc
            .get("components")
            .and_then(|components| components.get("schemas"))
            .and_then(|schemas| schemas.get(name))
        else {
            continue;
        };
        if contains_property_key(node, "excerpt_base64") {
            excerpt_owners.insert(name.to_owned());
        }
        if contains_property_key(node, "content_base64") {
            content_base64_owners.insert(name.to_owned());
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
        &[
            "schema_version",
            "policy_version",
            "run_id",
            "cohort_id",
            "assignment_id",
            "scope",
            "mode",
        ],
        &["candidate_policy"],
        &["languages", "shared_sources", "permitted_collaboration"],
        &[],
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
    assert_array_items(
        &doc,
        "ManifestSummary.permitted_collaboration",
        prop(manifest_summary, "permitted_collaboration"),
        "PermittedCollaboration",
    );
    assert!(!contains_property_key(manifest_summary, "files"));
    assert!(!contains_property_key(manifest_summary, "content_base64"));

    assert_closed_object(
        &doc,
        "SharedSourceSummary",
        &["registry_id", "provenance", "scope", "file_count"],
        &[],
        &[],
        &[],
    );
    let source_summary = schema(&doc, "SharedSourceSummary");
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
        &["submission_id", "reason", "code"],
        &["file_id", "path"],
        &[],
        &[],
    );
    let exclusion = schema(&doc, "ExclusionEntry");
    assert!(
        !contains_property_key(exclusion, "owner_kind")
            && !contains_property_key(exclusion, "owner_id"),
        "current scaffold ExclusionEntry must not emit future typed owners"
    );
    assert_refs(
        prop(exclusion, "submission_id"),
        "ExclusionEntry.submission_id",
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
        "reviewer identity must come from the token, not the request"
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
        &["items", "page_size", "view", "ordering", "coverage_caveats"],
        &["next_cursor"],
        &[],
        &[],
    );
    let page = schema(&doc, "PairPage");
    assert_array_items(&doc, "PairPage.items", prop(page, "items"), "PairRecord");
    assert_refs(
        prop(page, "next_cursor"),
        "PairPage.next_cursor",
        &["Id"],
    );
    let page_size = prop(page, "page_size");
    assert_type(&doc, "PairPage.page_size", page_size, "integer");
    assert_string_bound(&doc, "PairPage.page_size", page_size, "minimum", 1.0);
    assert_string_bound(&doc, "PairPage.page_size", page_size, "maximum", 200.0);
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
        "ComparisonScope",
        &["cohort_ids", "cross_cohort_authorized"],
        &[],
        &[],
        &[],
    );
    let comparison_scope = schema(&doc, "ComparisonScope");
    let cohort_ids = prop(comparison_scope, "cohort_ids");
    assert_min_items(&doc, "ComparisonScope.cohort_ids", cohort_ids, 1);
    assert_array_items(&doc, "ComparisonScope.cohort_ids", cohort_ids, "Id");
    assert_type(
        &doc,
        "ComparisonScope.cross_cohort_authorized",
        prop(comparison_scope, "cross_cohort_authorized"),
        "boolean",
    );

    assert_closed_object(
        &doc,
        "RegistryScope",
        &["assignment_ids", "cohort_ids"],
        &[],
        &[],
        &[],
    );
    let registry_scope = schema(&doc, "RegistryScope");
    for field in ["assignment_ids", "cohort_ids"] {
        let node = prop(registry_scope, field);
        assert_min_items(&doc, &format!("RegistryScope.{field}"), node, 1);
        assert_array_items(&doc, &format!("RegistryScope.{field}"), node, "Id");
    }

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
        &["registry_id", "provenance", "scope", "files"],
        &[],
        &[],
        &[],
    );
    let source = schema(&doc, "SharedSource");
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
    assert_refs(prop(source, "scope"), "SharedSource.scope", &["RegistryScope"]);
    let files = prop(source, "files");
    assert_min_items(&doc, "SharedSource.files", files, 1);
    assert_array_items(&doc, "SharedSource.files", files, "SubmissionFile");

    assert_closed_object(
        &doc,
        "PermittedCollaboration",
        &["group_id", "submission_ids"],
        &[],
        &[],
        &[],
    );
    let collaboration = schema(&doc, "PermittedCollaboration");
    let submit_ids = prop(collaboration, "submission_ids");
    assert_min_items(
        &doc,
        "PermittedCollaboration.submission_ids",
        submit_ids,
        2,
    );
    assert_array_items(
        &doc,
        "PermittedCollaboration.submission_ids",
        submit_ids,
        "Id",
    );

    assert_closed_object(
        &doc,
        "RunManifest",
        &[
            "schema_version",
            "policy_version",
            "run_id",
            "cohort_id",
            "assignment_id",
            "scope",
            "mode",
        ],
        &["candidate_policy"],
        &["languages", "shared_sources", "permitted_collaboration"],
        &[],
    );
    let manifest = schema(&doc, "RunManifest");
    assert_refs(prop(manifest, "scope"), "RunManifest.scope", &["ComparisonScope"]);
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
    assert_array_items(
        &doc,
        "RunManifest.permitted_collaboration",
        prop(manifest, "permitted_collaboration"),
        "PermittedCollaboration",
    );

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
        "EncoderVersion",
        &[
            "encoder_id",
            "preprocessing_version",
            "pooling",
            "version",
        ],
        &["artifact_id", "artifact_sha256"],
        &[],
        &[],
    );
    let encoder = schema(&doc, "EncoderVersion");
    assert_refs(
        prop(encoder, "artifact_id"),
        "EncoderVersion.artifact_id",
        &["Id"],
    );
    assert_refs(
        prop(encoder, "artifact_sha256"),
        "EncoderVersion.artifact_sha256",
        &["Sha256"],
    );

    assert_closed_object(
        &doc,
        "TokenizerVersion",
        &["tokenizer_id", "revision"],
        &[],
        &[],
        &[],
    );
    assert_closed_object(
        &doc,
        "NormalizationVersion",
        &["view_id", "version"],
        &[],
        &[],
        &[],
    );
    assert_closed_object(
        &doc,
        "ChunkingVersion",
        &["version", "filter_version", "parameters"],
        &[],
        &[],
        &[],
    );
    assert_refs(
        prop(schema(&doc, "ChunkingVersion"), "parameters"),
        "ChunkingVersion.parameters",
        &["ScalarMap"],
    );
    assert_closed_object(
        &doc,
        "CalibrationVersion",
        &["calibration_id", "version", "target", "reference_population"],
        &["base_rate"],
        &[],
        &[],
    );
    let calibration = schema(&doc, "CalibrationVersion");
    assert_enum_values(
        &doc,
        "CalibrationVersion.target",
        prop(calibration, "target"),
        &["copying_positive"],
    );
    assert_refs(
        prop(calibration, "base_rate"),
        "CalibrationVersion.base_rate",
        &["Unit"],
    );
    assert_closed_object(
        &doc,
        "ThresholdVersion",
        &["policy_id", "version"],
        &[],
        &[],
        &[],
    );
    assert_closed_object(
        &doc,
        "RuntimeEnvironment",
        &["summary", "offline", "external_processing_authorized"],
        &[],
        &[],
        &[],
    );
    let environment = schema(&doc, "RuntimeEnvironment");
    for field in ["offline", "external_processing_authorized"] {
        assert_type(
            &doc,
            &format!("RuntimeEnvironment.{field}"),
            prop(environment, field),
            "boolean",
        );
    }

    assert_closed_object(
        &doc,
        "VersionManifest",
        &[
            "input_snapshot_sha256",
            "pipeline_version",
            "encoder",
            "tokenizer",
            "normalization_versions",
            "chunking_version",
            "calibration_version",
            "threshold_version",
            "config_version",
            "random_seed",
            "runtime_environment",
        ],
        &["candidate_index"],
        &[],
        &[],
    );
    let versions = schema(&doc, "VersionManifest");
    assert!(
        !contains_property_key(versions, "replay_provenance"),
        "current scaffold VersionManifest must not emit future replay_provenance"
    );
    assert_refs(
        prop(versions, "input_snapshot_sha256"),
        "VersionManifest.input_snapshot_sha256",
        &["Sha256"],
    );
    assert_refs(
        prop(versions, "encoder"),
        "VersionManifest.encoder",
        &["EncoderVersion"],
    );
    assert_refs(
        prop(versions, "tokenizer"),
        "VersionManifest.tokenizer",
        &["TokenizerVersion"],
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
        "NormalizationVersion",
    );
    assert_refs(
        prop(versions, "candidate_index"),
        "VersionManifest.candidate_index",
        &["CandidateIndexSpec"],
    );
    assert_refs(
        prop(versions, "calibration_version"),
        "VersionManifest.calibration_version",
        &["CalibrationVersion"],
    );
    assert_refs(
        prop(versions, "threshold_version"),
        "VersionManifest.threshold_version",
        &["ThresholdVersion"],
    );
    assert_type(
        &doc,
        "VersionManifest.random_seed",
        prop(versions, "random_seed"),
        "integer",
    );
    assert_refs(
        prop(versions, "runtime_environment"),
        "VersionManifest.runtime_environment",
        &["RuntimeEnvironment"],
    );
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
