# Synthetic code sample I1 (generated fixture content).
# Excerpt from supplied synthetic reference module REF-7, licensed for classroom reuse.
# SPDX-License-Identifier: LicenseRef-Synthetic-Reference-Only
def moving_average(values, window):
    if window <= 0:
        raise ValueError("window must be positive")
    result = []
    for index in range(len(values) - window + 1):
        chunk = values[index:index + window]
        result.append(sum(chunk) / window)
    return result

# Student-written wrapper: print averages for a small series.
def report(series):
    return [round(value, 2) for value in moving_average(series, 3)]
