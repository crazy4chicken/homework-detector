# 合成代码样例 X1（仅用于开发夹具）。

def mean_range(values):
    ordered = sorted(values)
    return (ordered[0] + ordered[-1]) / 2


def median(values):
    """返回排序后位于中间的数（合成夹具内容）。"""
    ordered = sorted(values)
    middle = len(ordered) // 2
    if len(ordered) % 2:
        return ordered[middle]
    return (ordered[middle - 1] + ordered[middle]) / 2
