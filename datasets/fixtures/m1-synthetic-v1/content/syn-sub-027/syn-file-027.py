# Synthetic code sample N1 (generated fixture content).
# Shared module written together by both members of the permitted pair.

def is_palindrome(text):
    cleaned = [character.lower() for character in text if character.isalnum()]
    return cleaned == cleaned[::-1]


def count_vowels(text):
    return sum(1 for character in text.lower() if character in "aeiou")
