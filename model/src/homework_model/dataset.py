"""Dataset split exchange records shared with dataset preparation."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass
from enum import StrEnum

__all__ = [
    "CompanionMetadata",
    "CompanionMetadataMap",
    "DatasetExample",
    "HardNegativeClass",
    "Label",
    "Split",
]


class Label(StrEnum):
    """Explicit adjudication label ontology (REQ-027)."""

    COPYING_POSITIVE = "copying_positive"
    SHARED_SOURCE_NEGATIVE = "shared_source_negative"
    PERMITTED_COLLABORATION_NEGATIVE = "permitted_collaboration_negative"
    UNRELATED_NEGATIVE = "unrelated_negative"
    UNCERTAIN = "uncertain"


class HardNegativeClass(StrEnum):
    """Hard-negative classes labeled separately (REQ-028)."""

    STARTER_FILE_OR_TEMPLATE = "StarterFileOrTemplate"
    COMMON_LIBRARY_OR_BOILERPLATE = "CommonLibraryOrBoilerplate"
    CITED_OR_LICENSED_MATERIAL = "CitedOrLicensedMaterial"
    PERMITTED_GROUP_WORK = "PermittedGroupWork"
    PRIOR_YEAR_AUTHORIZED_REUSE = "PriorYearAuthorizedReuse"
    GENERATED_CODE = "GeneratedCode"


class Split(StrEnum):
    """Independent dataset splits used by the model lifecycle (REQ-030)."""

    TRAIN = "train"
    CALIBRATION = "calibration"
    TEST = "test"


@dataclass(frozen=True, slots=True)
class DatasetExample:
    """Human-adjudicated pair example exchanged between dataset and model.

    Identifiers are opaque strings. ``source_group_id`` identifies the
    independent unit (author/group, copying cluster, near-duplicate cluster,
    or shared source) that must not cross split boundaries.
    """

    example_id: str
    left_id: str
    right_id: str
    label: Label
    split: Split
    source_group_id: str


@dataclass(frozen=True, slots=True)
class CompanionMetadata:
    """Supplementary metadata for one DatasetExample, keyed by example_id.

    Carried outside the unchanged six-field exchange record so the evaluator
    can slice hard negatives, account for synthetic supplements, and resolve
    adjudication provenance.
    """

    hard_negative_class: HardNegativeClass | None
    synthetic: bool
    adjudication_id: str
    component_id: str | None = None


CompanionMetadataMap = Mapping[str, CompanionMetadata]
