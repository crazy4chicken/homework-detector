//! Deterministic generator for the approved expanded synthetic development fixture.
//!
//! Usage (from the repository root):
//!   cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --write
//!   cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --check
//!
//! This is a supplementary synthetic development fixture created under the
//! Lead/user's OD-04 approval and their follow-up selection of option 1
//! (expand the pure synthetic development fixture). It is not real data, is not
//! a replacement for m1-synthetic-v1, and must never be used as calibration or
//! locked-test data or as sole effectiveness evidence. All generated rows are
//! `synthetic = true` and `split = train`.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const FIXTURE_ID: &str = "m1-synthetic-development-v2";
const FIXTURE_VERSION: &str = "1.0.0";
const FIXTURE_DIRECTORY: &str = "m1-synthetic-v2";
const ONTOLOGY_VERSION: &str = "homework-ontology/1";
const DECISION_DATE: &str = "2026-12-21";
const ADJUDICATOR: &str = "synthetic-fixture-generator";
const GENERATOR_NAME: &str = "homework-datasets/m1-synthetic-fixture-generator-v2/1";
const GENERATOR_SOURCE_RELATIVE: &str = "datasets/src/bin/generate-m1-fixture-v2.rs";
const CHECKSUM_NOTE: &str =
    "SHA-256 over the exact bytes of this fixture file; all content is synthetic.";

struct Scenario {
    label: &'static str,
    hard_negative: Option<&'static str>,
    modality: &'static str,
    language: &'static str,
    length_regime: &'static str,
    cohort_size_regime: &'static str,
    group_size_regime: &'static str,
    assignment_family: &'static str,
    rationale: &'static str,
    left: String,
    right: String,
    left_anchor: String,
    right_anchor: String,
}

macro_rules! scenario {
    (
        $label:expr, $hard:expr, $modality:expr, $language:expr, $length:expr,
        $cohort:expr, $group:expr, $family:expr, $rationale:expr,
        $left:expr, $right:expr, $left_anchor:expr, $right_anchor:expr $(,)?
    ) => {
        Scenario {
            label: $label,
            hard_negative: $hard,
            modality: $modality,
            language: $language,
            length_regime: $length,
            cohort_size_regime: $cohort,
            group_size_regime: $group,
            assignment_family: $family,
            rationale: $rationale,
            left: $left.to_owned(),
            right: $right.to_owned(),
            left_anchor: $left_anchor.to_owned(),
            right_anchor: $right_anchor.to_owned(),
        }
    };
}

fn filler_helpers(prefix: &str, count: usize) -> String {
    let mut output = String::new();
    for index in 0..count {
        output.push_str(&format!(
            "def {prefix}_{index:02}(value):\n    \"\"\"Synthetic filler helper {prefix} {index}.\"\"\"\n    return value + {index}\n\n"
        ));
    }
    output
}

fn scenarios() -> Vec<Scenario> {
    // Scenario 1: long English text with a shared paragraph near the end.
    let s01_shared = "The salt marsh behind the ferry depot floods twice each day, and the survey team mapped how water moved through its narrow channels. They placed numbered stakes along the bank, noted the direction of the current at each stake, and compared those notes with the height of the tide.";
    let s01_left = format!(
        r##"Synthetic long-form essay T1 (generated fixture content).

The ferry depot opens before sunrise, when the first crew checks the ticket booth, the ramp, and the fuel gauge. On windy mornings the attendant writes the visibility reading on a whiteboard and calls the harbour office. Passengers waiting for the first crossing often bring flasks of tea and fold their tickets into the pockets of their coats.

My first visit to the depot was on a grey Tuesday in March. I counted eleven bicycles on the upper deck and watched two deckhands coil a bright orange rope. The ticket clerk explained that the morning schedule changes whenever the river is unusually high.

{s01_shared}

After the survey, the team drew a simple map and pinned it beside the timetable. The map is not a substitute for the official charts, but it helps visitors understand why the crossing can take longer after heavy rain.
"##
    );
    let s01_right = format!(
        r##"Synthetic long-form essay T2 (generated fixture content).

Fieldwork at a small harbour begins with careful listening. Before I joined the survey, I spent an hour on the upper deck recording the sounds around the depot: the bell at the gangway, the rattle of a trolley, and the low whistle that warns passengers when the ramp is raised.

The second morning was colder and clearer. A retired engineer showed me how to read the painted depth marks on the pier. He said that the oldest marks were repainted every spring, but their positions had not changed in twenty years.

{s01_shared}

These notes are meant for a class presentation. They describe a fictional place and a fictional survey; the observations were invented to give the development fixture a long passage whose shared section sits well inside both files.
"##
    );

    // Scenario 3: long code files with one shared distinctive function.
    let s03_shared = r##"def merge_intervals(intervals):
    ordered = sorted(intervals)
    merged = []
    for start, end in ordered:
        if merged and start <= merged[-1][1]:
            merged[-1] = (merged[-1][0], max(merged[-1][1], end))
        else:
            merged.append((start, end))
    return merged"##;
    let s03_left = [
        "# Synthetic long code sample L1 (generated fixture content).\n\n",
        filler_helpers("left_ledger", 12).as_str(),
        s03_shared,
        "\n\n# End of left synthetic file.\n",
    ]
    .concat();
    let s03_right = [
        "# Synthetic long code sample L2 (generated fixture content).\n\n",
        filler_helpers("right_calendar", 10).as_str(),
        s03_shared,
        "\n\n# End of right synthetic file.\n",
    ]
    .concat();

    // Scenario 2: exact duplicate short text (both sides identical).
    let s02_body = r##"Synthetic short reflection (generated fixture content).

A library card is a small promise: return the book, keep it dry, and tell the desk if a page is loose."##;

    vec![
        scenario!(
            "copying_positive",
            None,
            "text",
            "en",
            "long",
            "medium",
            "pair",
            "field_report",
            "Synthetic development-only annotation for a copying_positive long English text pair with a shared paragraph late in both files.",
            s01_left,
            s01_right,
            s01_shared,
            s01_shared
        ),
        scenario!(
            "copying_positive",
            None,
            "text",
            "en",
            "short",
            "small",
            "pair",
            "reflection",
            "Synthetic development-only exact-duplicate boundary pair: both sides have identical short content.",
            s02_body,
            s02_body,
            s02_body,
            s02_body
        ),
        scenario!(
            "copying_positive",
            None,
            "code",
            "en",
            "long",
            "large",
            "pair",
            "programming",
            "Synthetic development-only annotation for a copying_positive long code pair sharing one function near the end of each file.",
            s03_left,
            s03_right,
            s03_shared,
            s03_shared
        ),
        scenario!(
            "copying_positive",
            None,
            "text",
            "es",
            "medium",
            "medium",
            "pair",
            "essay",
            "Synthetic development-only annotation for a copying_positive Spanish text pair sharing one original synthetic paragraph.",
            r##"Ensayo sintético en español S1 (contenido de fixtura).

Para este trabajo visité la sala de lectura del archivo y pedí ver los planos que aún se conservan en buen estado. La archivera me explicó que cada carpeta lleva una etiqueta con el año y el nombre del distrito.

El archivo municipal de la ciudad ficticia de Valdemar guarda planos de puentes dibujados a mano. Cada plano incluye la fecha de construcción, el nombre del ingeniero y una nota sobre el caudal del río en verano.

Al final comparé dos puentes del mismo barrio y anoté las diferencias en mi cuaderno. Esta observación sirve de ejemplo para el informe de clase.
"##,
            r##"Ensayo sintético en español S2 (contenido de fixtura).

Mi visita al archivo comenzó con una explicación sobre las medidas de conservación. Las cajas se guardan en una sala con poca luz y la temperatura se revisa dos veces al día.

El archivo municipal de la ciudad ficticia de Valdemar guarda planos de puentes dibujados a mano. Cada plano incluye la fecha de construcción, el nombre del ingeniero y una nota sobre el caudal del río en verano.

Después dibujé una copia simplificada para mostrar en clase. El texto anterior es inventado y solo forma parte de esta fixtura de desarrollo.
"##,
            "El archivo municipal de la ciudad ficticia de Valdemar guarda planos de puentes dibujados a mano. Cada plano incluye la fecha de construcción, el nombre del ingeniero y una nota sobre el caudal del río en verano.",
            "El archivo municipal de la ciudad ficticia de Valdemar guarda planos de puentes dibujados a mano. Cada plano incluye la fecha de construcción, el nombre del ingeniero y una nota sobre el caudal del río en verano."
        ),
        scenario!(
            "copying_positive",
            None,
            "mixed",
            "en",
            "medium",
            "medium",
            "pair",
            "lab_report",
            "Synthetic development-only annotation for a copying_positive mixed markdown pair sharing a prose-and-code block.",
            r##"# Synthetic lab notebook M1 (generated fixture content)

## Setup

We timed a small pendulum for ten swings at each of five starting positions. A shared procedure paragraph and code block are reproduced in both notebooks.

A period estimate is the mean of five timings: each timing records ten swings, so the result is divided by ten.

```python
def period_from_swings(readings):
    mean = sum(readings) / len(readings)
    return mean / 10
```

Our own conclusion notes that the longest string gave the most stable result.
"##,
            r##"# Synthetic lab notebook M2 (generated fixture content)

## Setup

The bench was moved away from the window before we began. The following shared section appears in both notebooks as our common measurement note.

A period estimate is the mean of five timings: each timing records ten swings, so the result is divided by ten.

```python
def period_from_swings(readings):
    mean = sum(readings) / len(readings)
    return mean / 10
```

My individual note describes how we checked the stopwatch against the wall clock.
"##,
            "A period estimate is the mean of five timings: each timing records ten swings, so the result is divided by ten.\n\n```python\ndef period_from_swings(readings):\n    mean = sum(readings) / len(readings)\n    return mean / 10\n```",
            "A period estimate is the mean of five timings: each timing records ten swings, so the result is divided by ten.\n\n```python\ndef period_from_swings(readings):\n    mean = sum(readings) / len(readings)\n    return mean / 10\n```"
        ),
        scenario!(
            "shared_source_negative",
            Some("StarterFileOrTemplate"),
            "mixed",
            "en",
            "medium",
            "small",
            "pair",
            "lab_notebook",
            "Synthetic development-only annotation for shared_source_negative: both sides fill the same supplied starter notebook skeleton.",
            r##"# Synthetic starter notebook N1 (generated fixture content)

[PROVIDED STARTER NOTEBOOK - shared skeleton]
Name:
Question:
Prediction:
Method:
Code cell:
Discussion:

Prediction: the paper cup will keep water warm longer than the metal cup.
Method: I measured both cups after five minutes and recorded the result in the table.
Discussion: the cardboard sleeve probably reduced heat loss through the sides.
"##,
            r##"# Synthetic starter notebook N2 (generated fixture content)

[PROVIDED STARTER NOTEBOOK - shared skeleton]
Name:
Question:
Prediction:
Method:
Code cell:
Discussion:

Prediction: the painted can will rust more slowly in salt water than the unpainted can.
Method: I photographed both cans each morning for one week.
Discussion: the painted layer did not cover the bottom rim, so that area changed first.
"##,
            "[PROVIDED STARTER NOTEBOOK - shared skeleton]\nName:\nQuestion:\nPrediction:\nMethod:\nCode cell:\nDiscussion:",
            "[PROVIDED STARTER NOTEBOOK - shared skeleton]\nName:\nQuestion:\nPrediction:\nMethod:\nCode cell:\nDiscussion:"
        ),
        scenario!(
            "shared_source_negative",
            Some("CommonLibraryOrBoilerplate"),
            "code",
            "en",
            "very_short",
            "small",
            "pair",
            "programming",
            "Synthetic development-only annotation for shared_source_negative: both very short programs use the same standard imports and entry-point boilerplate.",
            r##"# Synthetic short program P1 (generated fixture content).
import json
import sys

def main():
    print("left synthetic sample")

if __name__ == "__main__":
    main()
"##,
            r##"# Synthetic short program P2 (generated fixture content).
import json
import sys

def main():
    print("right synthetic sample")

if __name__ == "__main__":
    main()
"##,
            "import json\nimport sys\n\n",
            "import json\nimport sys\n\n"
        ),
        scenario!(
            "shared_source_negative",
            Some("CitedOrLicensedMaterial"),
            "text",
            "zh-CN",
            "medium",
            "medium",
            "pair",
            "essay",
            "Synthetic development-only annotation for shared_source_negative: both Chinese texts quote the same supplied synthetic reading with attribution.",
            r##"合成阅读材料 H1（仅用于开发夹具）。

参考读物提供了一段可以注明出处后引用的文字。我先用自己的话概括其观点，再把引文放进第二段。

正如材料所述：“潮间带是潮水退去后仍保留海水的小洼地，因此其中的生物会经历温度与盐度的迅速变化。”（合成读物 P-21。）

随后我补充了一个虚构的观察：退潮后，浅水洼里的水温会随着阳光照射而升高。
"##,
            r##"合成阅读材料 H2（仅用于开发夹具）。

我先把引文放在开头，并在后面说明它和本小组观察的关系。以下文字来自同一份合成读物。

资料中写道：“潮间带是潮水退去后仍保留海水的小洼地，因此其中的生物会经历温度与盐度的迅速变化。”

我把这句话与校外的潮间带观察记录作了比较，并注明原文已经出现在提供的阅读材料中。
"##,
            "潮间带是潮水退去后仍保留海水的小洼地，因此其中的生物会经历温度与盐度的迅速变化。",
            "潮间带是潮水退去后仍保留海水的小洼地，因此其中的生物会经历温度与盐度的迅速变化。"
        ),
        scenario!(
            "shared_source_negative",
            Some("PriorYearAuthorizedReuse"),
            "text",
            "es",
            "medium",
            "medium",
            "pair",
            "essay",
            "Synthetic development-only annotation for shared_source_negative: a current Spanish text reuses a prior-year archive paragraph that was authorized for reuse.",
            r##"Ensayo sintético J1 (muestra del año actual, contenido de fixtura).

La política de reutilización de este ejemplo sintético permite usar un párrafo del archivo anterior cuando el docente lo autoriza.

El párrafo reutilizado dice: "El huerto escolar puede estudiarse como un ecosistema pequeño, porque la sombra, la humedad del suelo y los insectos visitantes cambian de una esquina a otra."

Para la tarea de este año añadí nuevas mediciones de temperatura del suelo tomadas antes y después del almuerzo.
"##,
            r##"Ensayo sintético J2 (archivo autorizado del año anterior, contenido de fixtura).

El siguiente párrafo fue aprobado para su reutilización en años posteriores por el docente del curso ficticio: "El huerto escolar puede estudiarse como un ecosistema pequeño, porque la sombra, la humedad del suelo y los insectos visitantes cambian de una esquina a otra."

El proyecto original incluía también un plano dibujado a mano de los canteros.
"##,
            "El huerto escolar puede estudiarse como un ecosistema pequeño, porque la sombra, la humedad del suelo y los insectos visitantes cambian de una esquina a otra.",
            "El huerto escolar puede estudiarse como un ecosistema pequeño, porque la sombra, la humedad del suelo y los insectos visitantes cambian de una esquina a otra."
        ),
        scenario!(
            "shared_source_negative",
            Some("GeneratedCode"),
            "mixed",
            "en",
            "medium",
            "medium",
            "pair",
            "analysis_report",
            "Synthetic development-only annotation for shared_source_negative: both mixed reports contain a dataclass block emitted by the same code generator.",
            r##"# Synthetic data report R1 (generated fixture content)

The appendix below was produced automatically from the table schema by a code generator. Only the commentary around it is written by the student.

```python
@dataclass(frozen=True)
class ReadingRow:
    sample_id: str
    sensor: str
    value: float
    valid: bool
```

My commentary explains why two sensor readings were excluded from the chart.
"##,
            r##"# Synthetic data report R2 (generated fixture content)

I used the same generator template as the other report to produce the appendix from the same schema.

```python
@dataclass(frozen=True)
class ReadingRow:
    sample_id: str
    sensor: str
    value: float
    valid: bool
```

My commentary compares the noon readings with the readings taken just after sunrise.
"##,
            "@dataclass(frozen=True)\nclass ReadingRow:\n    sample_id: str\n    sensor: str\n    value: float\n    valid: bool",
            "@dataclass(frozen=True)\nclass ReadingRow:\n    sample_id: str\n    sensor: str\n    value: float\n    valid: bool"
        ),
        scenario!(
            "permitted_collaboration_negative",
            Some("PermittedGroupWork"),
            "text",
            "zh-CN",
            "medium",
            "medium",
            "small_group",
            "group_report",
            "Synthetic development-only annotation for permitted_collaboration_negative: both permitted group members include the same jointly authored Chinese section.",
            r##"合成小组报告 M1（仅用于开发夹具）。

指导教师允许两位成员共同完成这一段，并在各自报告中保留相同的文字。

我们小组用同一张表格记录了三种纸飞机在室内滑行的距离。每位成员各飞三次，并把测量结果一起核对后才写入报告。

我的个人反思部分记录了我们如何分配折叠、投掷和记录的任务。
"##,
            r##"合成小组报告 M2（仅用于开发夹具）。

以下段落由两位组员共同撰写，并经过双方确认后提交。

我们小组用同一张表格记录了三种纸飞机在室内滑行的距离。每位成员各飞三次，并把测量结果一起核对后才写入报告。

我的个人反思部分说明了我们在测量前如何统一投掷的高度。
"##,
            "我们小组用同一张表格记录了三种纸飞机在室内滑行的距离。每位成员各飞三次，并把测量结果一起核对后才写入报告。",
            "我们小组用同一张表格记录了三种纸飞机在室内滑行的距离。每位成员各飞三次，并把测量结果一起核对后才写入报告。"
        ),
        scenario!(
            "permitted_collaboration_negative",
            Some("PermittedGroupWork"),
            "code",
            "zh-CN",
            "medium",
            "medium",
            "small_group",
            "programming",
            "Synthetic development-only annotation for permitted_collaboration_negative: both permitted pair members share the same jointly written Python module with Chinese comments.",
            r##"# 合成代码样例 N1（仅用于开发夹具）。
# 以下模块由两位成员在允许的协作任务中共同完成。

def average(values):
    """返回列表的平均值；空列表返回 0。"""
    return sum(values) / len(values) if values else 0.0


def largest_gap(values):
    ordered = sorted(values)
    return max((b - a for a, b in zip(ordered, ordered[1:])), default=0)
"##,
            r##"# 合成代码样例 N2（仅用于开发夹具）。
# 以下模块由两位成员在允许的协作任务中共同完成。

def average(values):
    """返回列表的平均值；空列表返回 0。"""
    return sum(values) / len(values) if values else 0.0


def below_average(values):
    cut = average(values)
    return [value for value in values if value < cut]
"##,
            "def average(values):\n    \"\"\"返回列表的平均值；空列表返回 0。\"\"\"\n    return sum(values) / len(values) if values else 0.0",
            "def average(values):\n    \"\"\"返回列表的平均值；空列表返回 0。\"\"\"\n    return sum(values) / len(values) if values else 0.0"
        ),
        scenario!(
            "unrelated_negative",
            None,
            "text",
            "en",
            "very_short",
            "small",
            "pair",
            "short_answer",
            "Synthetic development-only very-short unrelated_negative text boundary; each side is a single distinct sentence.",
            "The kettle boiled.",
            "Three chairs stood in a row.",
            "The kettle boiled.",
            "Three chairs stood in a row."
        ),
        scenario!(
            "unrelated_negative",
            None,
            "code",
            "en",
            "very_short",
            "small",
            "pair",
            "short_answer",
            "Synthetic development-only very-short unrelated_negative code boundary; each side is a tiny distinct function.",
            "def double(value):\n    return value * 2\n",
            "def is_even(value):\n    return value % 2 == 0\n",
            "def double(value):\n    return value * 2\n",
            "def is_even(value):\n    return value % 2 == 0\n"
        ),
        scenario!(
            "unrelated_negative",
            None,
            "text",
            "es",
            "short",
            "small",
            "pair",
            "short_answer",
            "Synthetic development-only annotation for unrelated_negative: two Spanish texts concern different topics and share no passage.",
            r##"Texto sintético P1 (contenido de fixtura).

La estación de tren del pueblo ficticio de Aranda abre su sala de espera a las seis de la mañana. Los bancos de madera fueron restaurados por un grupo de vecinos y el reloj de la pared todavía funciona.
"##,
            r##"Texto sintético P2 (contenido de fixtura).

El mercado de artesanías de la plaza ficticia de Lumen se instala solo los sábados. Los puestos exhiben cestas tejidas, cuadernos cosidos a mano y pequeñas lámparas hechas con papel reciclado.
"##,
            r##"Texto sintético P1 (contenido de fixtura).

La estación de tren del pueblo ficticio de Aranda abre su sala de espera a las seis de la mañana. Los bancos de madera fueron restaurados por un grupo de vecinos y el reloj de la pared todavía funciona.
"##,
            r##"Texto sintético P2 (contenido de fixtura).

El mercado de artesanías de la plaza ficticia de Lumen se instala solo los sábados. Los puestos exhiben cestas tejidas, cuadernos cosidos a mano y pequeñas lámparas hechas con papel reciclado.
"##
        ),
        scenario!(
            "unrelated_negative",
            None,
            "text",
            "ja",
            "short",
            "small",
            "pair",
            "short_answer",
            "Synthetic development-only annotation for unrelated_negative: two Japanese texts concern different topics and share no passage.",
            r##"合成テキスト J1（開発用フィクスチャ）。

図書館の窓際には、古い地図を集めた小さな棚がある。訪れた人は、付箋に気づいたことを書いて地図の余白に貼ることができる。
"##,
            r##"合成テキスト J2（開発用フィクスチャ）。

商店街の角にあるパン屋は、毎朝五時に生地をこね始める。店内の黒板には、その日の焼き上がり時刻が白いチョークで書かれている。
"##,
            r##"合成テキスト J1（開発用フィクスチャ）。

図書館の窓際には、古い地図を集めた小さな棚がある。訪れた人は、付箋に気づいたことを書いて地図の余白に貼ることができる。
"##,
            r##"合成テキスト J2（開発用フィクスチャ）。

商店街の角にあるパン屋は、毎朝五時に生地をこね始める。店内の黒板には、その日の焼き上がり時刻が白いチョークで書かれている。
"##
        ),
        scenario!(
            "uncertain",
            None,
            "text",
            "en",
            "short",
            "small",
            "pair",
            "short_answer",
            "Synthetic development-only annotation kept as uncertain: both short observations contain the same generic sentence but the context does not determine whether it is copying or a common expression.",
            r##"Synthetic short observation U1 (generated fixture content).

The result was within the expected range. I therefore repeated the measurement once to check the instrument reading.
"##,
            r##"Synthetic short observation U2 (generated fixture content).

Before the lesson began, the teacher placed three beakers on the front bench. The result was within the expected range.
"##,
            "The result was within the expected range.",
            "The result was within the expected range."
        ),
        scenario!(
            "uncertain",
            None,
            "code",
            "en",
            "short",
            "small",
            "pair",
            "programming",
            "Synthetic development-only annotation kept as uncertain: both short functions share a very common guard idiom whose origin is ambiguous.",
            r##"# Synthetic code sample V1 (generated fixture content).

def collect(items):
    if not items:
        return []
    return [item for item in items if item is not None]
"##,
            r##"# Synthetic code sample V2 (generated fixture content).

def clean(items):
    if not items:
        return []
    return sorted(set(items))
"##,
            "    if not items:\n        return []",
            "    if not items:\n        return []"
        ),
        scenario!(
            "uncertain",
            None,
            "text",
            "zh-CN",
            "short",
            "small",
            "pair",
            "short_answer",
            "Synthetic development-only annotation kept as uncertain: both Chinese short texts contain the same generic sentence whose origin is ambiguous.",
            r##"合成短文 W1（仅用于开发夹具）。

在整理问卷时，我注意到多数同学都提到了时间安排的问题。我们需要进一步分析这些数据。随后我按年级把答案分组，并统计了每组的人数。
"##,
            r##"合成短文 W2（仅用于开发夹具）。

老师先介绍了本周的实验安排，并要求每位同学记录观察结果。我们需要进一步分析这些数据。我把记录本中的日期和温度抄进了表格。
"##,
            "我们需要进一步分析这些数据。",
            "我们需要进一步分析这些数据。"
        ),
        scenario!(
            "copying_positive",
            None,
            "code",
            "zh-CN",
            "medium",
            "medium",
            "pair",
            "programming",
            "Synthetic development-only annotation for a copying_positive Chinese-comment Python pair sharing one function with a UTF-8 docstring.",
            r##"# 合成代码样例 X1（仅用于开发夹具）。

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
"##,
            r##"# 合成代码样例 X2（仅用于开发夹具）。

def median(values):
    """返回排序后位于中间的数（合成夹具内容）。"""
    ordered = sorted(values)
    middle = len(ordered) // 2
    if len(ordered) % 2:
        return ordered[middle]
    return (ordered[middle - 1] + ordered[middle]) / 2


def spread(values):
    return max(values) - min(values)
"##,
            "def median(values):\n    \"\"\"返回排序后位于中间的数（合成夹具内容）。\"\"\"\n    ordered = sorted(values)\n    middle = len(ordered) // 2\n    if len(ordered) % 2:\n        return ordered[middle]\n    return (ordered[middle - 1] + ordered[middle]) / 2",
            "def median(values):\n    \"\"\"返回排序后位于中间的数（合成夹具内容）。\"\"\"\n    ordered = sorted(values)\n    middle = len(ordered) // 2\n    if len(ordered) % 2:\n        return ordered[middle]\n    return (ordered[middle - 1] + ordered[middle]) / 2"
        ),
        scenario!(
            "copying_positive",
            None,
            "text",
            "en",
            "short",
            "small",
            "pair",
            "reflection",
            "Synthetic development-only boundary pair with multibyte UTF-8 punctuation and an emoji inside the shared span.",
            r##"Synthetic multilingual-note sample Y1 (generated fixture content).

I arrived at the corner shop just after noon, carrying a map with three pencil marks on it.

The courier left a note at the café: “Your parcel is behind the blue door — ring twice.” 🧭

I followed the directions and found the parcel inside a wooden crate.
"##,
            r##"Synthetic multilingual-note sample Y2 (generated fixture content).

My neighbour asked me to collect a delivery while she was visiting her sister.

The courier left a note at the café: “Your parcel is behind the blue door — ring twice.” 🧭

Everything matched the message, so I signed the receipt and went home.
"##,
            "The courier left a note at the café: “Your parcel is behind the blue door — ring twice.” 🧭",
            "The courier left a note at the café: “Your parcel is behind the blue door — ring twice.” 🧭"
        ),
        scenario!(
            "shared_source_negative",
            Some("CommonLibraryOrBoilerplate"),
            "text",
            "en",
            "short",
            "medium",
            "pair",
            "lab_report",
            "Synthetic development-only annotation for shared_source_negative: both short reports include the same standard report footer boilerplate while their observations differ.",
            r##"Synthetic report Z1 (generated fixture content).

Our group observed that warm water cleared the blue dye from the filter more quickly than cold water.

[STANDARD SYNTHETIC REPORT FOOTER - shared boilerplate]
Prepared for the synthetic course assignment.
All observations are recorded in SI units unless stated otherwise.
This footer is provided to every submission as standard formatting.
"##,
            r##"Synthetic report Z2 (generated fixture content).

My team recorded the height of a bouncing ball after each of six drops from the same bench.

[STANDARD SYNTHETIC REPORT FOOTER - shared boilerplate]
Prepared for the synthetic course assignment.
All observations are recorded in SI units unless stated otherwise.
This footer is provided to every submission as standard formatting.
"##,
            "[STANDARD SYNTHETIC REPORT FOOTER - shared boilerplate]\nPrepared for the synthetic course assignment.\nAll observations are recorded in SI units unless stated otherwise.\nThis footer is provided to every submission as standard formatting.",
            "[STANDARD SYNTHETIC REPORT FOOTER - shared boilerplate]\nPrepared for the synthetic course assignment.\nAll observations are recorded in SI units unless stated otherwise.\nThis footer is provided to every submission as standard formatting."
        ),
    ]
}

// ---------------------------------------------------------------------------
// Self-contained SHA-256 (standard library only; deliberately kept in this
// binary so the v1 generator/source hash and its committed fixture stay
// unchanged).
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

fn sha256_hex(data: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_length = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_length.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (index, word) in words.iter_mut().take(16).enumerate() {
            let start = index * 4;
            *word = u32::from_be_bytes([
                chunk[start],
                chunk[start + 1],
                chunk[start + 2],
                chunk[start + 3],
            ]);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(SHA256_K[index])
                .wrapping_add(words[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
    let mut output = String::with_capacity(64);
    for word in state {
        output.push_str(&format!("{word:08x}"));
    }
    output
}

// ---------------------------------------------------------------------------
// JSON rendering helpers.
// ---------------------------------------------------------------------------

fn json_string(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 2);
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                output.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => output.push(other),
        }
    }
    output.push('"');
    output
}

fn json_optional_string(value: Option<&str>) -> String {
    match value {
        Some(text) => json_string(text),
        None => "null".to_owned(),
    }
}

struct ExchangeRow {
    example_id: String,
    left_id: String,
    right_id: String,
    label: &'static str,
    split: &'static str,
    source_group_id: String,
}

fn render_exchange(rows: &[ExchangeRow]) -> String {
    let mut output = String::from("{\n  \"examples\": [\n");
    for (index, row) in rows.iter().enumerate() {
        output.push_str(&format!(
            "    {{\"example_id\": {}, \"left_id\": {}, \"right_id\": {}, \"label\": {}, \"split\": {}, \"source_group_id\": {}}}",
            json_string(&row.example_id),
            json_string(&row.left_id),
            json_string(&row.right_id),
            json_string(row.label),
            json_string(row.split),
            json_string(&row.source_group_id)
        ));
        if index + 1 < rows.len() {
            output.push(',');
        }
        output.push('\n');
    }
    output.push_str("  ]\n}\n");
    output
}

struct MetadataEntry {
    example_id: String,
    hard_negative_class: Option<&'static str>,
    adjudication_id: String,
}

fn render_metadata(entries: &[MetadataEntry]) -> String {
    let mut output = String::from("{\n");
    for (index, entry) in entries.iter().enumerate() {
        output.push_str(&format!("  {}: {{\n", json_string(&entry.example_id)));
        output.push_str(&format!(
            "    \"hard_negative_class\": {},\n",
            json_optional_string(entry.hard_negative_class)
        ));
        output.push_str("    \"synthetic\": true,\n");
        output.push_str(&format!(
            "    \"adjudication_id\": {}\n",
            json_string(&entry.adjudication_id)
        ));
        output.push_str("  }");
        if index + 1 < entries.len() {
            output.push(',');
        }
        output.push('\n');
    }
    output.push_str("}\n");
    output
}

struct SpanOut {
    side: &'static str,
    file_id: String,
    content_sha256: String,
    start_byte: usize,
    end_byte: usize,
}

struct AdjudicationOut {
    adjudication_id: String,
    rationale: String,
    spans: Vec<SpanOut>,
}

fn render_adjudications(entries: &[AdjudicationOut]) -> String {
    let mut output = String::from("{\n");
    for (index, entry) in entries.iter().enumerate() {
        output.push_str(&format!("  {}: {{\n", json_string(&entry.adjudication_id)));
        output.push_str(&format!(
            "    \"adjudication_id\": {},\n",
            json_string(&entry.adjudication_id)
        ));
        output.push_str(&format!(
            "    \"adjudicator\": {},\n",
            json_string(ADJUDICATOR)
        ));
        output.push_str(&format!(
            "    \"adjudicated_on\": {},\n",
            json_string(DECISION_DATE)
        ));
        output.push_str(&format!(
            "    \"definition_version\": {},\n",
            json_string(ONTOLOGY_VERSION)
        ));
        output.push_str(&format!(
            "    \"rationale\": {},\n",
            json_string(&entry.rationale)
        ));
        output.push_str("    \"supporting_spans\": [\n");
        for (span_index, span) in entry.spans.iter().enumerate() {
            output.push_str("      {\n");
            output.push_str(&format!("        \"side\": {},\n", json_string(span.side)));
            output.push_str(&format!(
                "        \"file_id\": {},\n",
                json_string(&span.file_id)
            ));
            output.push_str(&format!(
                "        \"content_sha256\": {},\n",
                json_string(&span.content_sha256)
            ));
            output.push_str(&format!("        \"start_byte\": {},\n", span.start_byte));
            output.push_str(&format!("        \"end_byte\": {}\n", span.end_byte));
            output.push_str("      }");
            if span_index + 1 < entry.spans.len() {
                output.push(',');
            }
            output.push('\n');
        }
        output.push_str("    ],\n    \"group_id\": null\n  }");
        if index + 1 < entries.len() {
            output.push(',');
        }
        output.push('\n');
    }
    output.push_str("}\n");
    output
}

struct FileEntry {
    file_id: String,
    submission_id: String,
    path: String,
    media_type: &'static str,
    language: &'static str,
    content_sha256: String,
    byte_length: usize,
}

fn render_content_manifest(entries: &[FileEntry]) -> String {
    let mut output = String::from("{\n  \"files\": [\n");
    for (index, entry) in entries.iter().enumerate() {
        output.push_str("    {\n");
        output.push_str(&format!(
            "      \"file_id\": {},\n",
            json_string(&entry.file_id)
        ));
        output.push_str(&format!(
            "      \"submission_id\": {},\n",
            json_string(&entry.submission_id)
        ));
        output.push_str(&format!("      \"path\": {},\n", json_string(&entry.path)));
        output.push_str(&format!(
            "      \"media_type\": {},\n",
            json_string(entry.media_type)
        ));
        output.push_str(&format!(
            "      \"language\": {},\n",
            json_string(entry.language)
        ));
        output.push_str(&format!(
            "      \"content_sha256\": {},\n",
            json_string(&entry.content_sha256)
        ));
        output.push_str(&format!("      \"byte_length\": {},\n", entry.byte_length));
        output.push_str("      \"synthetic\": true\n    }");
        if index + 1 < entries.len() {
            output.push(',');
        }
        output.push('\n');
    }
    output.push_str("  ]\n}\n");
    output
}

fn render_strata(scenarios: &[Scenario]) -> String {
    let mut output = String::from("{\n");
    for (index, scenario) in scenarios.iter().enumerate() {
        let number = index + 1;
        let example_id = format!("syn2-ex-{number:03}");
        output.push_str(&format!("  {}: {{\n", json_string(&example_id)));
        output.push_str(&format!(
            "    \"modality\": {},\n",
            json_string(scenario.modality)
        ));
        output.push_str(&format!(
            "    \"language\": {},\n",
            json_string(scenario.language)
        ));
        output.push_str(&format!(
            "    \"length_regime\": {},\n",
            json_string(scenario.length_regime)
        ));
        output.push_str(&format!(
            "    \"cohort_size_regime\": {},\n",
            json_string(scenario.cohort_size_regime)
        ));
        output.push_str(&format!(
            "    \"group_size_regime\": {},\n",
            json_string(scenario.group_size_regime)
        ));
        output.push_str(&format!(
            "    \"assignment_family\": {}\n",
            json_string(scenario.assignment_family)
        ));
        output.push_str("  }");
        if index + 1 < scenarios.len() {
            output.push(',');
        }
        output.push('\n');
    }
    output.push_str("}\n");
    output
}

fn render_string_counts(counts: &BTreeMap<&str, usize>) -> String {
    let mut output = String::new();
    for (index, (key, value)) in counts.iter().enumerate() {
        output.push_str(&json_string(key));
        output.push_str(": ");
        output.push_str(&value.to_string());
        if index + 1 < counts.len() {
            output.push(',');
        }
        output.push('\n');
    }
    output
}

fn add_count(counts: &mut BTreeMap<&'static str, usize>, key: &'static str) {
    *counts.entry(key).or_insert(0) += 1;
}

fn push_count_object(output: &mut String, name: &str, counts: &BTreeMap<&str, usize>) {
    output.push_str(&format!("    \"{name}\": {{\n"));
    for line in render_string_counts(counts).lines() {
        output.push_str("      ");
        output.push_str(line);
        output.push('\n');
    }
    output.push_str("    },\n");
}

fn render_readme() -> &'static str {
    r##"# m1-synthetic-v2 - expanded pure synthetic development fixture

Status: **development-only, all content synthetic**. This fixture was created for
the Lead/user's OD-04 follow-up selection of option 1: expand the pure synthetic
development fixture. It is a supplementary fixture to `m1-synthetic-v1` and does
not replace or modify it.

Every row is `synthetic = true` and `split = train`. There are no real
submissions, no calibration or test rows, no locked-test content, and no resolver
access. It must never be the sole evidence of effectiveness, must not be reported
as a formal evaluation result, and must not be used for calibration or threshold
fitting. It exists only for standalone `uv` model development/debugging and
development-only structural checks.

## What is new relative to m1-synthetic-v1

- 22 new examples / 44 original generated content files.
- Modalities: text, code, and mixed Markdown-with-code examples.
- Languages: English (`en`), Spanish (`es`), Simplified Chinese (`zh-CN`), and
  Japanese (`ja`).
- Boundary cases: a long text with its shared paragraph near the end, long code
  files, very short single-sentence and tiny-function examples, an exact-duplicate
  full-content pair, and multibyte UTF-8 punctuation/emoji inside a shared span.
- Complete synthetic `strata.json` tags for every example (`modality`, `language`,
  `length_regime`, `cohort_size_regime`, `group_size_regime`, `assignment_family`).
  These tags are developer labels chosen to exercise slice keys; they are not
  real cohort properties.

## Files

- `manifest.json` - identity, approval, generation provenance, counts, hashes.
- `exchange.json` - the unchanged six-field exchange rows only:
  `example_id`, `left_id`, `right_id`, `label`, `split`, `source_group_id`.
- `companion_metadata.json` - map keyed by `example_id` with
  `hard_negative_class` (or `null`), `synthetic`, and `adjudication_id`.
- `adjudications.json` - synthetic annotations keyed by `adjudication_id`,
  including gold-style supporting spans with raw UTF-8 byte offsets. The
  adjudicator is the generator, not a human.
- `content_manifest.json` - generated files with path, media type, language,
  content SHA-256, byte length, and `synthetic = true`.
- `strata.json` - per-example synthetic slice tags keyed by `example_id`.
- `content/` - original synthetic text, code, and mixed Markdown files.

## Loading with the model `uv` workflow

Run from `model/` after `uv sync --locked`:

```python
import json
from pathlib import Path

from homework_model import CompanionMetadata, DatasetExample, HardNegativeClass, Label, Split

fixture = Path("../datasets/fixtures/m1-synthetic-v2")
rows = json.loads((fixture / "exchange.json").read_text(encoding="utf-8"))["examples"]
examples = [
    DatasetExample(
        example_id=row["example_id"],
        left_id=row["left_id"],
        right_id=row["right_id"],
        label=Label(row["label"]),
        split=Split(row["split"]),
        source_group_id=row["source_group_id"],
    )
    for row in rows
]
raw_meta = json.loads((fixture / "companion_metadata.json").read_text(encoding="utf-8"))
companion = {
    key: CompanionMetadata(
        hard_negative_class=(
            HardNegativeClass(value["hard_negative_class"])
            if value["hard_negative_class"] is not None
            else None
        ),
        synthetic=value["synthetic"],
        adjudication_id=value["adjudication_id"],
    )
    for key, value in raw_meta.items()
}
strata = json.loads((fixture / "strata.json").read_text(encoding="utf-8"))
```

## Regenerating and checking

From the repository root:

```text
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --write
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --check
```
"##
}

fn expected_fixture_files() -> BTreeMap<String, String> {
    let mut generated: BTreeMap<String, String> = BTreeMap::new();
    let scenarios = scenarios();
    let mut rows = Vec::new();
    let mut metadata = Vec::new();
    let mut adjudications = Vec::new();
    let mut file_entries = Vec::new();
    let mut label_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut hard_negative_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut modality_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut language_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut length_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut cohort_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut group_counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut family_counts: BTreeMap<&'static str, usize> = BTreeMap::new();

    for (index, scenario) in scenarios.iter().enumerate() {
        let number = index + 1;
        let example_id = format!("syn2-ex-{number:03}");
        let adjudication_id = format!("syn2-adj-{number:03}");
        let left_submission = format!("syn2-sub-{:03}", 2 * number - 1);
        let right_submission = format!("syn2-sub-{:03}", 2 * number);
        let left_file_id = format!("syn2-file-{:03}", 2 * number - 1);
        let right_file_id = format!("syn2-file-{:03}", 2 * number);
        let extension = match scenario.modality {
            "code" => "py",
            "mixed" => "md",
            _ => "txt",
        };
        let left_path = format!("content/{left_submission}/{left_file_id}.{extension}");
        let right_path = format!("content/{right_submission}/{right_file_id}.{extension}");
        let left_sha = sha256_hex(scenario.left.as_bytes());
        let right_sha = sha256_hex(scenario.right.as_bytes());
        let left_start = scenario
            .left
            .find(&scenario.left_anchor)
            .unwrap_or_else(|| panic!("left anchor missing for scenario {number}"));
        let right_start = scenario
            .right
            .find(&scenario.right_anchor)
            .unwrap_or_else(|| panic!("right anchor missing for scenario {number}"));
        assert!(
            !scenario.left_anchor.is_empty() && !scenario.right_anchor.is_empty(),
            "anchors must be non-empty"
        );
        let left_end = left_start + scenario.left_anchor.len();
        let right_end = right_start + scenario.right_anchor.len();
        assert!(left_start < left_end && left_end <= scenario.left.len());
        assert!(right_start < right_end && right_end <= scenario.right.len());

        generated.insert(left_path.clone(), scenario.left.clone());
        generated.insert(right_path.clone(), scenario.right.clone());

        let rationale = format!(
            "{} This record was generated for a pure synthetic development-only fixture and is not a human adjudication of real student work.",
            scenario.rationale
        );
        rows.push(ExchangeRow {
            example_id: example_id.clone(),
            left_id: left_submission.clone(),
            right_id: right_submission.clone(),
            label: scenario.label,
            split: "train",
            source_group_id: format!("syn2-group-{number:03}"),
        });
        metadata.push(MetadataEntry {
            example_id: example_id.clone(),
            hard_negative_class: scenario.hard_negative,
            adjudication_id: adjudication_id.clone(),
        });
        adjudications.push(AdjudicationOut {
            adjudication_id: adjudication_id.clone(),
            rationale,
            spans: vec![
                SpanOut {
                    side: "left",
                    file_id: left_file_id.clone(),
                    content_sha256: left_sha.clone(),
                    start_byte: left_start,
                    end_byte: left_end,
                },
                SpanOut {
                    side: "right",
                    file_id: right_file_id.clone(),
                    content_sha256: right_sha.clone(),
                    start_byte: right_start,
                    end_byte: right_end,
                },
            ],
        });
        file_entries.push(FileEntry {
            file_id: left_file_id,
            submission_id: left_submission,
            path: left_path,
            media_type: scenario.modality,
            language: scenario.language,
            content_sha256: left_sha,
            byte_length: scenario.left.len(),
        });
        file_entries.push(FileEntry {
            file_id: right_file_id,
            submission_id: right_submission,
            path: right_path,
            media_type: scenario.modality,
            language: scenario.language,
            content_sha256: right_sha,
            byte_length: scenario.right.len(),
        });

        add_count(&mut label_counts, scenario.label);
        add_count(
            &mut hard_negative_counts,
            scenario.hard_negative.unwrap_or("none"),
        );
        add_count(&mut modality_counts, scenario.modality);
        add_count(&mut language_counts, scenario.language);
        add_count(&mut length_counts, scenario.length_regime);
        add_count(&mut cohort_counts, scenario.cohort_size_regime);
        add_count(&mut group_counts, scenario.group_size_regime);
        add_count(&mut family_counts, scenario.assignment_family);
    }

    let exchange = render_exchange(&rows);
    let companion = render_metadata(&metadata);
    let adjudication_text = render_adjudications(&adjudications);
    let content_manifest = render_content_manifest(&file_entries);
    let strata = render_strata(&scenarios);

    let exchange_sha = sha256_hex(exchange.as_bytes());
    let companion_sha = sha256_hex(companion.as_bytes());
    let adjudications_sha = sha256_hex(adjudication_text.as_bytes());
    let content_manifest_sha = sha256_hex(content_manifest.as_bytes());
    let strata_sha = sha256_hex(strata.as_bytes());

    let source_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("bin")
        .join("generate-m1-fixture-v2.rs");
    let source_bytes = fs::read(&source_path).expect("v2 generator source must be readable");
    // Hash a canonical LF representation so a checkout with CRLF line endings
    // can still verify the same fixture.
    let source_text =
        String::from_utf8(source_bytes).expect("v2 generator source must be UTF-8 text");
    let source_sha = sha256_hex(source_text.replace("\r\n", "\n").as_bytes());

    let mut manifest = String::from("{\n");
    manifest.push_str(&format!("  \"fixture_id\": {},\n", json_string(FIXTURE_ID)));
    manifest.push_str(&format!(
        "  \"fixture_version\": {},\n",
        json_string(FIXTURE_VERSION)
    ));
    manifest.push_str(&format!(
        "  \"fixture_directory\": {},\n",
        json_string(FIXTURE_DIRECTORY)
    ));
    manifest.push_str("  \"status\": \"development-only\",\n");
    manifest.push_str("  \"synthetic\": true,\n");
    manifest.push_str("  \"real_content\": false,\n");
    manifest.push_str("  \"authorization\": null,\n");
    manifest.push_str("  \"authorization_note\": \"No real data is used. This supplementary fixture is created under OD-04 approval and the Lead/user follow-up selection of option 1 to expand pure synthetic development fixtures; it is not an IngestionAuthorization for real content.\",\n");
    manifest.push_str("  \"relationship_to_v1\": \"Independent supplementary synthetic development fixture; does not replace or modify m1-synthetic-v1.\",\n");
    manifest.push_str("  \"approval\": {\n");
    manifest.push_str("    \"decision_id\": \"OD-04\",\n");
    manifest.push_str("    \"follow_up_selection\": \"option 1: expand the pure synthetic development fixture\",\n");
    manifest.push_str("    \"decision\": \"approved\",\n");
    manifest.push_str("    \"approved_by\": \"Lead/user\",\n");
    manifest.push_str(&format!(
        "    \"approved_on\": {},\n",
        json_string(DECISION_DATE)
    ));
    manifest.push_str("    \"scope\": \"Supplementary pure synthetic development-only fixture m1-synthetic-v2; all rows train-only; never effectiveness evidence.\"\n");
    manifest.push_str("  },\n");
    manifest.push_str("  \"generation_provenance\": {\n");
    manifest.push_str(&format!(
        "    \"generator_name\": {},\n",
        json_string(GENERATOR_NAME)
    ));
    manifest.push_str(&format!(
        "    \"generator_source\": {},\n",
        json_string(GENERATOR_SOURCE_RELATIVE)
    ));
    manifest.push_str(&format!(
        "    \"generator_source_sha256\": {},\n",
        json_string(&source_sha)
    ));
    manifest.push_str("    \"command\": \"cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --write\",\n");
    manifest.push_str("    \"deterministic\": true,\n");
    manifest.push_str("    \"seed\": \"not_applicable_deterministic_procedural_generator\",\n");
    manifest.push_str(&format!(
        "    \"generated_on\": {},\n",
        json_string(DECISION_DATE)
    ));
    manifest.push_str("    \"method\": \"Every synthetic submission body, identifier, label, rationale, supporting span, strata tag, and hash was produced procedurally by the generator source named above. No real student submissions, author identities, identity mappings, or external texts were used.\"\n");
    manifest.push_str("  },\n");
    manifest.push_str(&format!(
        "  \"ontology_version\": {},\n",
        json_string(ONTOLOGY_VERSION)
    ));
    manifest.push_str("  \"label_values\": [\"copying_positive\", \"shared_source_negative\", \"permitted_collaboration_negative\", \"unrelated_negative\", \"uncertain\"],\n");
    manifest.push_str("  \"hard_negative_values\": [\"StarterFileOrTemplate\", \"CommonLibraryOrBoilerplate\", \"CitedOrLicensedMaterial\", \"PermittedGroupWork\", \"PriorYearAuthorizedReuse\", \"GeneratedCode\"],\n");
    manifest.push_str("  \"splits_present\": [\"train\"],\n");
    manifest.push_str("  \"synthetic_split_rule\": \"All rows are synthetic and pinned to train; no calibration or test rows exist in this fixture (REQ-031).\",\n");
    manifest.push_str("  \"coverage_features\": [\n");
    manifest.push_str("    \"22 supplementary synthetic examples covering text, code, and mixed Markdown-with-code\",\n");
    manifest.push_str("    \"languages en, es, zh-CN, ja\",\n");
    manifest.push_str("    \"long text and long code boundary examples\",\n");
    manifest.push_str("    \"very short single-sentence and tiny-function boundary examples\",\n");
    manifest.push_str("    \"exact-duplicate full-content boundary example\",\n");
    manifest.push_str("    \"UTF-8 multibyte punctuation and emoji inside a shared span\",\n");
    manifest.push_str("    \"per-example synthetic ExampleStratum tags in strata.json\"\n");
    manifest.push_str("  ],\n");
    manifest.push_str("  \"usage_restrictions\": [\n");
    manifest.push_str("    \"development-only: debug and development measurement only\",\n");
    manifest.push_str(
        "    \"never sole evidence of effectiveness and not for formal evaluation claims\",\n",
    );
    manifest.push_str("    \"not calibration and not test data\",\n");
    manifest.push_str("    \"contains no locked-test content, locked-test labels, locked-test gold spans, or resolver access\",\n");
    manifest.push_str("    \"no real student data, identity mappings, or external texts\"\n");
    manifest.push_str("  ],\n");
    manifest.push_str("  \"contents\": {\n");
    manifest.push_str("    \"exchange\": \"exchange.json\",\n");
    manifest.push_str("    \"companion_metadata\": \"companion_metadata.json\",\n");
    manifest.push_str("    \"adjudications\": \"adjudications.json\",\n");
    manifest.push_str("    \"content_manifest\": \"content_manifest.json\",\n");
    manifest.push_str("    \"strata\": \"strata.json\",\n");
    manifest.push_str("    \"content_root\": \"content\",\n");
    manifest.push_str("    \"readme\": \"README.md\"\n");
    manifest.push_str("  },\n");
    manifest.push_str("  \"counts\": {\n");
    manifest.push_str(&format!("    \"total_examples\": {},\n", rows.len()));
    manifest.push_str(&format!(
        "    \"total_submissions\": {},\n",
        file_entries.len()
    ));
    manifest.push_str(&format!(
        "    \"total_content_files\": {},\n",
        file_entries.len()
    ));
    push_count_object(&mut manifest, "examples_by_label", &label_counts);
    push_count_object(
        &mut manifest,
        "examples_by_hard_negative_class",
        &hard_negative_counts,
    );
    push_count_object(&mut manifest, "examples_by_modality", &modality_counts);
    push_count_object(&mut manifest, "examples_by_language", &language_counts);
    push_count_object(&mut manifest, "examples_by_length_regime", &length_counts);
    push_count_object(
        &mut manifest,
        "examples_by_cohort_size_regime",
        &cohort_counts,
    );
    push_count_object(
        &mut manifest,
        "examples_by_group_size_regime",
        &group_counts,
    );
    push_count_object(
        &mut manifest,
        "examples_by_assignment_family",
        &family_counts,
    );
    manifest.pop();
    manifest.pop();
    manifest.push_str("\n  },\n");
    manifest.push_str("  \"artifact_sha256\": {\n");
    manifest.push_str(&format!(
        "    \"exchange.json\": {},\n",
        json_string(&exchange_sha)
    ));
    manifest.push_str(&format!(
        "    \"companion_metadata.json\": {},\n",
        json_string(&companion_sha)
    ));
    manifest.push_str(&format!(
        "    \"adjudications.json\": {},\n",
        json_string(&adjudications_sha)
    ));
    manifest.push_str(&format!(
        "    \"content_manifest.json\": {},\n",
        json_string(&content_manifest_sha)
    ));
    manifest.push_str(&format!(
        "    \"strata.json\": {},\n",
        json_string(&strata_sha)
    ));
    manifest.push_str(&format!(
        "    \"checksum_note\": {}\n",
        json_string(CHECKSUM_NOTE)
    ));
    manifest.push_str("  },\n");
    manifest.push_str("  \"artifact_hash_verification\": \"Recompute SHA-256 over the exact bytes of each named file to verify this manifest; the manifest does not contain its own hash.\"\n");
    manifest.push_str("}\n");

    generated.insert("manifest.json".to_owned(), manifest);
    generated.insert("exchange.json".to_owned(), exchange);
    generated.insert("companion_metadata.json".to_owned(), companion);
    generated.insert("adjudications.json".to_owned(), adjudication_text);
    generated.insert("content_manifest.json".to_owned(), content_manifest);
    generated.insert("strata.json".to_owned(), strata);
    generated.insert("README.md".to_owned(), render_readme().to_owned());
    generated
}

fn output_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(FIXTURE_DIRECTORY)
}

fn write_fixture(expected: &BTreeMap<String, String>, output: &Path) -> Result<(), String> {
    if output.exists() {
        fs::remove_dir_all(output)
            .map_err(|error| format!("could not clear {}: {error}", output.display()))?;
    }
    for (relative, content) in expected {
        let destination = output.join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
        }
        fs::write(&destination, content.as_bytes())
            .map_err(|error| format!("could not write {}: {error}", destination.display()))?;
    }
    Ok(())
}

fn collect_relative_files(
    root: &Path,
    current: &Path,
    result: &mut Vec<String>,
) -> Result<(), String> {
    let entries = fs::read_dir(current)
        .map_err(|error| format!("could not read {}: {error}", current.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("directory entry error: {error}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_relative_files(root, &path, result)?;
        } else if path.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| format!("path prefix error: {error}"))?
                .to_string_lossy()
                .replace('\\', "/");
            result.push(relative);
        }
    }
    Ok(())
}

fn check_fixture(expected: &BTreeMap<String, String>, output: &Path) -> Result<(), String> {
    if !output.is_dir() {
        return Err(format!(
            "fixture directory is missing: {}",
            output.display()
        ));
    }
    let mut problems = Vec::new();
    for (relative, content) in expected {
        let path = output.join(relative);
        match fs::read(&path) {
            Ok(actual) if actual == content.as_bytes() => {}
            Ok(_) => problems.push(format!("content differs: {relative}")),
            Err(_) => problems.push(format!("missing generated file: {relative}")),
        }
    }
    let mut actual_files = Vec::new();
    collect_relative_files(output, output, &mut actual_files)?;
    for relative in &actual_files {
        if !expected.contains_key(relative) {
            problems.push(format!("unexpected file in fixture: {relative}"));
        }
    }
    if problems.is_empty() {
        println!(
            "fixture check passed: {} files match the deterministic generator",
            expected.len()
        );
        Ok(())
    } else {
        for problem in &problems {
            eprintln!("{problem}");
        }
        Err(format!(
            "fixture check failed with {} problem(s)",
            problems.len()
        ))
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = match args.as_slice() {
        [flag] if flag == "--write" => "--write",
        [flag] if flag == "--check" => "--check",
        _ => {
            eprintln!("usage: generate-m1-fixture-v2 --write | --check");
            std::process::exit(2);
        }
    };
    let expected = expected_fixture_files();
    let output = output_directory();
    let result = if mode == "--write" {
        write_fixture(&expected, &output).map(|_| {
            println!("wrote {} files to {}", expected.len(), output.display());
        })
    } else {
        check_fixture(&expected, &output)
    };
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{check_fixture, expected_fixture_files, output_directory, sha256_hex};

    #[test]
    fn sha256_matches_standard_test_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn committed_fixture_matches_deterministic_generator() {
        let expected = expected_fixture_files();
        assert_eq!(expected.len(), 51);
        assert!(expected.contains_key("manifest.json"));
        assert!(expected.contains_key("strata.json"));
        check_fixture(&expected, &output_directory())
            .expect("the committed v2 fixture must match the deterministic generator");
    }
}
