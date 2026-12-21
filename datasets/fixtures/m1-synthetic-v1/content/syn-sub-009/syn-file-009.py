# Synthetic code sample E1 (generated fixture content).
# PROVIDED STARTER TEMPLATE - shared skeleton, not student logic.
def read_records(path):
    """Starter skeleton: replace this body with your own implementation."""
    raise NotImplementedError

def summarize(records):
    """Starter skeleton: replace this body with your own implementation."""
    raise NotImplementedError

# Student implementation: count how many records mention the colour blue.
def count_blue(records):
    return sum(1 for record in records if "blue" in record.lower())
