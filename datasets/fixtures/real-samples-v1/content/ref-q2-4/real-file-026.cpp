class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (!head || !head->next) return head;

        ListNode *p = head, *q = head;
        int n = 1;
        while (q->next) { q = q->next; ++n; }

        if (!(k %= n)) return head;

        q->next = head;
        for (int i = 1; i < n - k; ++i) p = p->next;

        ListNode *ans = p->next;
        p->next = nullptr;
        return ans;
    }
};
