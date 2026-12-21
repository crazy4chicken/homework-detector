# Synthetic long code sample L1 (generated fixture content).

def left_ledger_00(value):
    """Synthetic filler helper left_ledger 0."""
    return value + 0

def left_ledger_01(value):
    """Synthetic filler helper left_ledger 1."""
    return value + 1

def left_ledger_02(value):
    """Synthetic filler helper left_ledger 2."""
    return value + 2

def left_ledger_03(value):
    """Synthetic filler helper left_ledger 3."""
    return value + 3

def left_ledger_04(value):
    """Synthetic filler helper left_ledger 4."""
    return value + 4

def left_ledger_05(value):
    """Synthetic filler helper left_ledger 5."""
    return value + 5

def left_ledger_06(value):
    """Synthetic filler helper left_ledger 6."""
    return value + 6

def left_ledger_07(value):
    """Synthetic filler helper left_ledger 7."""
    return value + 7

def left_ledger_08(value):
    """Synthetic filler helper left_ledger 8."""
    return value + 8

def left_ledger_09(value):
    """Synthetic filler helper left_ledger 9."""
    return value + 9

def left_ledger_10(value):
    """Synthetic filler helper left_ledger 10."""
    return value + 10

def left_ledger_11(value):
    """Synthetic filler helper left_ledger 11."""
    return value + 11

def merge_intervals(intervals):
    ordered = sorted(intervals)
    merged = []
    for start, end in ordered:
        if merged and start <= merged[-1][1]:
            merged[-1] = (merged[-1][0], max(merged[-1][1], end))
        else:
            merged.append((start, end))
    return merged

# End of left synthetic file.
