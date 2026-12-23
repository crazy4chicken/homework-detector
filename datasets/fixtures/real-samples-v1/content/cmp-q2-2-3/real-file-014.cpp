class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (head == nullptr) return nullptr;

        int n = 1;
        ListNode* end = head;

        while (end->next != nullptr) {
            end = end->next;
            n++;
        }

        int x = k % n;
        if (x == 0) return head;

        end->next = head;

        ListNode* p = head;
        for (int i = 1; i < n - x; i++) {
            p = p->next;
        }

        ListNode* newHead = p->next;
        p->next = nullptr;

        return newHead;
    }
};
