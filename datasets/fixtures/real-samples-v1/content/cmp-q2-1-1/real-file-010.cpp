class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (!head || !head->next || k <= 0) return head;

        ListNode* p = head;
        int len = 1;
        while (p->next) {
            p = p->next;
            ++len;
        }

        int move = len - k % len;
        if (move == len) return head;

        p->next = head;

        for (int i = 0; i < move; ++i) {
            p = p->next;
        }

        ListNode* res = p->next;
        p->next = nullptr;
        return res;
    }
};
