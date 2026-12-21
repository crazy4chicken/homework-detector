# Synthetic code sample S2 (generated fixture content).

def running_total(values):
    total = 0
    for value in values:
        total += value
    return total


def average(values):
    if not values:
        return 0.0
    return running_total(values) / len(values)
