class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (!head || !head->next) return head;

        ListNode* tail = head;
        int len = 0;

        while (tail) {
            len++;
            if (tail->next == NULL) break;
            tail = tail->next;
        }

        k = k % len;
        if (k == 0) return head;

        tail->next = head;

        ListNode* cur = head;
        int m = len - k - 1;

        while (m--) {
            cur = cur->next;
        }

        ListNode* res = cur->next;
        cur->next = nullptr;

        return res;
    }
};
