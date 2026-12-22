class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (!head || !head->next || k == 0) return head;

        ListNode dummy(0);
        dummy.next = head;

        ListNode* last = head;
        int size = 1;
        while (last->next) {
            last = last->next;
            ++size;
        }

        int cut = size - k % size;
        if (cut == size) return head;

        ListNode* prev = &dummy;
        while (--cut > 0) {
            prev = prev->next;
        }

        last->next = head;
        head = prev->next;
        prev->next = nullptr;
        return head;
    }
};
