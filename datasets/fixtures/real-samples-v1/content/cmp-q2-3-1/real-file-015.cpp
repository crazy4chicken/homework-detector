class Solution {
private:
    int getLength(ListNode* node) {
        int c = 0;
        while (node) {
            c++;
            node = node->next;
        }
        return c;
    }

public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (!head || !head->next) return head;
        int total = getLength(head);
        int realK = k % total;
        if (!realK) return head;

        ListNode* cutNode = head;
        int idx = 1;
        while (idx < total - realK) {
            cutNode = cutNode->next;
            idx++;
        }

        ListNode* ans = cutNode->next;
        cutNode->next = nullptr;

        ListNode* t = ans;
        while (t && t->next) t = t->next;
        if (t) t->next = head;

        return ans;
    }
};
