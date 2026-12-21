"""Evaluation protocol for model assessment on exchanged dataset splits."""

from __future__ import annotations

from collections.abc import Sequence
from typing import Protocol, TypeVar, runtime_checkable

from .dataset import CompanionMetadataMap, DatasetExample

__all__ = ["Evaluator"]

ReportT = TypeVar("ReportT", covariant=True)


@runtime_checkable
class Evaluator(Protocol[ReportT]):
    """Evaluates a model without fitting on the evaluated examples."""

    def evaluate(
        self,
        examples: Sequence[DatasetExample],
        companion_metadata: CompanionMetadataMap | None = None,
    ) -> ReportT:
        """Evaluate on the declared split and return a typed report.

        Evaluation must respect split locks, report coverage and slice
        context, and derive uncertainty by independent unit (REQ-031,
        REQ-041, REQ-042). It must not tune thresholds or refit on test data.
        Optional ``companion_metadata`` is keyed by ``example_id`` and carries
        hard-negative class, synthetic flag, and adjudication ID outside the
        six-field exchange record.
        """
        ...
