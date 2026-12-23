class Solution {
public:
    ListNode* rotateRight(ListNode* head, int k) {
        if (!head || !head->next) return head;

        int n = 1;
        ListNode* p = head;
        while (p->next) {
            p = p->next;
            n++;
        }

        int real_k = k % n;
        if (!real_k) return head;

        // 闭合链表
        ListNode* old_tail = p;
        old_tail->next = head;

        // 新尾节点距离原头节点 n - real_k - 1 步
        ListNode* new_tail = head;
        for (int i = 0; i < n - real_k - 1; i++) {
            new_tail = new_tail->next;
        }

        ListNode* ans = new_tail->next;
        new_tail->next = nullptr;
        return ans;
    }
};
