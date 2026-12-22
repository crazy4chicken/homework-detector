class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (head == nullptr || head->next == nullptr) return head;

        ListNode* fast = head;
        ListNode* slow = head;

        int count = 0;
        while (fast->next != nullptr) {
            fast = fast->next;
            ++count;
        }
        ++count;

        int shift = k % count;
        if (shift == 0) return head;

        fast->next = head;

        int cut = count - shift - 1;
        while (cut--) {
            slow = slow->next;
        }

        ListNode* ans = slow->next;
        slow->next = nullptr;
        return ans;
    }
};
