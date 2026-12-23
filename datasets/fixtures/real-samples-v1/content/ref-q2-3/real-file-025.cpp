class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (!head || !head->next) return head;

        int cnt = 0;
        ListNode* cur = head;
        while (cur) {
            ++cnt;
            cur = cur->next;
        }

        int move = k % cnt;
        if (move == 0) return head;

        ListNode* split = head;
        for (int i = 1; i < cnt - move; ++i) {
            split = split->next;
        }

        ListNode* front = head;
        ListNode* back = split->next;
        split->next = nullptr;

        ListNode* backTail = back;
        while (backTail->next) {
            backTail = backTail->next;
        }
        backTail->next = front;

        return back;
    }
};
