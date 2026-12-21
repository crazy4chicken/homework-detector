# Synthetic data report R1 (generated fixture content)

The appendix below was produced automatically from the table schema by a code generator. Only the commentary around it is written by the student.

```python
@dataclass(frozen=True)
class ReadingRow:
    sample_id: str
    sensor: str
    value: float
    valid: bool
```

My commentary explains why two sensor readings were excluded from the chart.
