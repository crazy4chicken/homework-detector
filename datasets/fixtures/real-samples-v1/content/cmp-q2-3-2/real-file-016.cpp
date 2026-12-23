class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (head == NULL || head->next == NULL) return head;

        int len = 0;
        ListNode* p = head;
        while (p != NULL) {
            len++;
            p = p->next;
        }

        int shift = k % len;
        if (shift == 0) return head;

        ListNode* prev = head;
        for (int i = 0; i < len - shift - 1; i++) {
            prev = prev->next;
        }

        ListNode* old_head = head;
        ListNode* new_head = prev->next;
        prev->next = NULL;

        ListNode* tail = new_head;
        while (tail->next != NULL) {
            tail = tail->next;
        }
        tail->next = old_head;
        return new_head;
    }
};
