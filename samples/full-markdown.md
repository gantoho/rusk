---
title: Markdown 全语法对照样例
tags: [markdown, theme, sample, syntax]
---

# Markdown 全语法对照样例

> 这份文档按语法类别组织，用来检查 Rusk 投影模式下的全部渲染样式。
> 把光标移进任意结构，被隐藏的 Markdown 标记会就地显现；按 **Ctrl+M** 可切换源码视图逐字对照。

## 标题

### 三级标题

#### 四级标题

##### 五级标题

###### 六级标题

### 带属性的标题 {#custom-heading .lead}

### 带 **粗体**、*斜体* 和 `代码` 的标题

### 关闭式井号标题 ###

Setext 一级标题
===============

Setext 二级标题
---------------

一个等号的 Setext 一级标题
=

一个减号的 Setext 二级标题
-

多行 Setext 标题
第二行文字
=============

## 段落与换行

这是一段普通段落，包含 **粗体**、*斜体*、***粗斜体***、**粗体中的 *斜体* 强调**、~~删除线~~、**~~粗体删除线~~**、==高亮==、==带 **格式** 的高亮==、`行内代码`，以及一个足够长、用来检查窗口边缘自然换行的句子——折行只是显示层的行为，不会改动源码。

这一行末尾有两个空格，产生硬换行  
这是硬换行后的文字。

这一行末尾有一个反斜杠，同样产生硬换行\
这也是硬换行后的文字。

## 内联元素

行内链接：[CommonMark 规范](https://commonmark.org "CommonMark Spec")。

引用式链接：[CommonMark 规范][spec]、折叠式：[spec][]、快捷式：[spec]。

自动链接：<https://example.com>、<mail@example.com>；GFM 裸链接：https://rusk.example.com

行内数学：$a^2 + b^2 = c^2$；脚注引用：这一句带一个脚注[^note]，另带第二个脚注[^tip]。

代码中可以出现反引号：`a ``tick`` b`；代码两端可以有空格：` code `。

转义与实体：\*这不是斜体\*、\`这不是代码\`、\==不是高亮==、&amp;、&copy;、&#169;。

## 引用

> 一级引用，包含 **粗体**、*斜体*、==高亮==、`代码` 与[链接](https://example.com)。
>
> > 二级引用。
> >
> > > 三级引用。
>
> 引用可以省略后续行的标记，
这一行是惰性续行，仍属于同一个引用段落。
>
> 引用中的列表：
>
> - 引用列表项
> - 第二项
>
> 引用中的代码：
>
> ```rust
> fn quoted() {}
> ```
>
> 引用中的标题：
>
> ### 引用内标题

## 列表

### 无序列表

- 减号列表项
- 第二项，带 **粗体**
  - 嵌套第二层
    - 嵌套第三层
  - 嵌套第二层第二项
- 回到第一层

### 不同标记的无序列表

* 星号项
* 第二项

+ 加号项
+ 第二项

### 有序列表

1. 第一项
2. 第二项
   1. 嵌套有序项
   2. 嵌套有序项
3. 第三项

3. 从数字三开始
4. 下一项

1) 右括号分隔
2) 第二项

### 松散列表

- 第一段。

  同一列表项的第二段。

- 另一个列表项。

### 列表中的代码块

- 列表项可以包含围栏代码：

  ```text
  code inside a list item
  ```

- 列表项也可以包含缩进代码：

      indented code inside a list item

### 任务列表

- [ ] 未完成任务
- [x] 已完成任务
- [X] 大写 X 也算完成

### 列表中的引用

- 列表项可以包含引用：

  > 引用在列表项内，包含 **粗体**。

## 代码块

### 反引号围栏

```rust
fn main() {
    println!("hello, rusk");
}
```

### 无语言围栏

```
plain text
with two lines
```

### 波浪线围栏

~~~python
def project(source: str) -> str:
    return source
~~~

### 缩进代码块

    indented code line one
    indented code line two

### 围栏邻接段落

围栏前后都紧贴段落，检查代码卡片与段落的间距：

```text
existing block one
```

上方是一个代码块，下方是另一个代码块：

```text
existing block two
```

紧邻的第二个之后立刻再出现一个：

```
existing block three
```

## 表格

| 左对齐 | 居中 | 右对齐 |
|:-------|:----:|-------:|
| Alpha  | **粗体** | 42 |
| `code` | ==高亮== | $x^2$ |
| 竖线 \| 转义 | [链接](https://example.com) | ~~删除~~ |
| 中文   | 值   | 3.14 |

## 分隔线

两条横线之间是分隔线：

---

星号分隔线：

***

下划线分隔线：

___

带空格的横线同样是分隔线：

- - -

## HTML

行内 HTML：<span style="color: #c00">红色文本</span>、<kbd>Ctrl</kbd>+<kbd>M</kbd>、<sup>上标</sup> 与 <sub>下标</sub>。

<div>
  <strong>HTML 块</strong>
  <p>块级 HTML 按源码原样显示。</p>
</div>

<!-- 这是一个 HTML 注释块 -->

## 数学公式块

行内公式 $a^2 + b^2 = c^2$ 已在上面出现；下面是独立的公式块：

$$
\int_0^1 x^2\,dx = \frac{1}{3}
$$

多行公式同样有效：

$$
\begin{aligned}
a &= b + c \\
d &= e - f
\end{aligned}
$$

## 图片

行内图片带标题：

![Rusk 封面](assets/cover.png "Rusk cover")

引用式图片：

![Rusk 封面][cover]

[cover]: assets/cover.png "Rusk cover"

## 链接引用与脚注

链接引用定义在投影中隐藏，把光标移到定义所在行才会显示源码。

[CommonMark 规范][spec] 使用完整引用式写法。

[spec]: https://commonmark.org "CommonMark"

脚注一[^note]，脚注二[^tip]，同一脚注也可以重复引用[^note]。

[^note]: 第一个脚注定义。
[^tip]: 第二个脚注定义，可以包含 **粗体** 和 `代码`。
