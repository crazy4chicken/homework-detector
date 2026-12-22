class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (head == NULL || head->next == NULL || k <= 0) return head;

        int total = 1;
        ListNode* last = head;
        while (last->next != NULL) {
            last = last->next;
            ++total;
        }

        int offset = k % total;
        if (offset == 0) return head;

        last->next = head;
        ListNode* breakPoint = head;
        for (int idx = 0; idx < total - offset - 1; ++idx) {
            if (breakPoint->next != NULL) {
                breakPoint = breakPoint->next;
            }
        }

        ListNode* headNew = breakPoint->next;
        breakPoint->next = NULL;
        return headNew;
    }
};
