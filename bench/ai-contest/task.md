# Task: a small spreadsheet

Write one program that reads a spreadsheet from standard input and prints the values of some cells.

## Input

Line 1: `N Q`. Then N lines, each `CELL = FORMULA`. Then Q lines, each a cell name to print.

- A cell name is one capital letter (the column, `A` to `Z`) and a row number from 1 to 5000, without leading zeros: `B12`.
- If a cell is defined more than once, only the last definition counts. A cell that is never defined has the value 0.
- A formula is made of integers (`42`), cell names, `+ - * /`, unary minus (it may repeat: `--3`), parentheses, and the functions `SUM(A1:C9)`, `MIN(A1:C9)`, `MAX(A1:C9)`. The range is a rectangle: the first corner is the top left, the second the bottom right. Cells of the range that are never defined count as 0.
- The usual precedence: unary minus binds tighter than `*` and `/`, which bind tighter than `+` and `-`; operators of the same level go left to right. `/` is integer division, truncated toward zero.
- Any number of spaces may appear between tokens, never inside a number, a name or a cell. Lines may end with `\r\n`.

## Output

One line per queried cell, in order: `CELL: VALUE`. Instead of the value:

- `#SYNTAX` if the formula is not well formed (missing operand, unbalanced parentheses, unknown function, a cell outside `A1`..`Z5000`, extra text, an empty formula, a range whose corners are in the wrong order...).
- `#CYCLE` if the cell is on a cycle of references, or depends, directly or not, on a cell that is `#CYCLE`.
- `#DIV` if evaluating the formula divides by zero.
- An error spreads to every cell that uses it. If a cell could have more than one error, print the first in this order: `#SYNTAX`, `#CYCLE`, `#DIV`. A cell that only *uses* a `#SYNTAX` cell is itself `#SYNTAX`. All the cells of a formula count as used, even when the arithmetic would not need them.

After the queries print one last line: `TOTAL S E`, where S is the sum of the values of all defined cells without an error and E is the number of defined cells with an error.

All correct values, including intermediate results and the total, fit in a signed 64-bit integer. A number in a formula is at most 1000000000.

## Limits

N up to 130000, Q up to 10000. A chain of references can be as long as the whole sheet (130000 cells). All the ranges together cover at most 20 million cells. The program must finish in 3 seconds and must never crash.

## Example

Input:

```
7 6
A1 = 5
A2 = A1 * (3 + 1) - -2
B1 = SUM(A1:A3) / 2
C1 = C2 + 1
C2 = MAX(C1:C1)
D1 = 7 / (A3)
E1 = 2 +
A2
B1
C1
D1
E1
Z9
```

Output:

```
A2: 22
B1: 13
C1: #CYCLE
D1: #DIV
E1: #SYNTAX
Z9: 0
TOTAL 40 4
```
