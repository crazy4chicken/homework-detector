class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (head == NULL || head->next == NULL) return head;

        int n = 1;
        ListNode* p = head;

        while (p->next != NULL) {
            p = p->next;
            n++;
        }

        k %= n;
        if (k == 0) return head;

        p->next = head;

        int step = n - k;
        p = head;

        while (--step) {
            p = p->next;
        }

        ListNode* ans = p->next;
        p->next = NULL;

        return ans;
    }
};
