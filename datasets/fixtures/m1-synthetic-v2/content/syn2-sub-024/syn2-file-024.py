# 合成代码样例 N2（仅用于开发夹具）。
# 以下模块由两位成员在允许的协作任务中共同完成。

def average(values):
    """返回列表的平均值；空列表返回 0。"""
    return sum(values) / len(values) if values else 0.0


def below_average(values):
    cut = average(values)
    return [value for value in values if value < cut]
