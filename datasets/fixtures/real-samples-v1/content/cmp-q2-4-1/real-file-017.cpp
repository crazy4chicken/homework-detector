class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (head == nullptr || head->next == nullptr) return head;

        ListNode* slow = head;
        ListNode* fast = head;
        int len = 1;
        while (fast->next != nullptr) {
            fast = fast->next;
            len++;
        }

        k = k % len;
        if (k == 0) return head;

        fast->next = head;
        int steps = len - k;
        for (int i = 1; i < steps; i++) {
            slow = slow->next;
        }

        ListNode* res = slow->next;
        slow->next = nullptr;
        return res;
    }
};
