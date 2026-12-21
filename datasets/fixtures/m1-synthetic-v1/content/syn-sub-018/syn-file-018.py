# Synthetic code sample I2 (generated fixture content).
# Adapted from the supplied synthetic reference module REF-7 with attribution retained.
# SPDX-License-Identifier: LicenseRef-Synthetic-Reference-Only
def moving_average(values, window):
    if window <= 0:
        raise ValueError("window must be positive")
    result = []
    for index in range(len(values) - window + 1):
        chunk = values[index:index + window]
        result.append(sum(chunk) / window)
    return result

# Student-written caller: try the function on one short example.
series = [4, 8, 12, 16]
print(moving_average(series, 2))
