# Motion director

`motiondirector` changes the motion plan of an animation or a transition. It sends one chat request, applies the returned unified diff locally and hands on the new plan as text. There is no second request. An answer that does not fit fails the step with `empty-result` and carries its cost.

nanoodle-js runs the website's own code for this, with [Patchling](https://github.com/255BITS/patchling). This page describes what of it can be reached here, so that another language can do the same without either. The shared cases `provider/motion-answers` hold more than 300 answers with what has to come out.

## The plan

The director's `target` chooses the kind of plan. An omitted target defaults to `animate2d`. For a `transitionimage` step, choose its `effect`, either `particlemorph` or `inktransition`. A saved blank, `null` or list is invalid. Refuse it before paying for the director or an earlier step that supplies its prompt. The target is a [select setting](SPEC-io.md#how-values-are-read) on the step and stays out of the JSON. The director always writes all the keys of the chosen plan in the order given below.

### Animate 2D

An `animate2d` plan has ten keys.

| Key | Default | Value |
| --- | --- | --- |
| `path` | `"drift"` | `drift`, `orbit`, `figure8`, `bounce`, `still` or `custom` |
| `x`, `y` | 50 | the middle of the path in percent, a number from 0 to 100 |
| `size` | 42 | the longer side of the picture in percent of the shorter side of the film, a number from 1 to 100 |
| `travel` | 18 | how far it moves, in percent, a number from 0 to 45 |
| `tilt` | 0 | degrees, a number from -360 to 360 |
| `cycles` | 1 | how often it goes along the path, a whole number from 1 to 6 |
| `trail` | 0 | shadows behind it, a whole number from 0 to 8 |
| `effect` | `"none"` | `none`, `fireflies`, `current`, `stars`, `aurora`, `petals`, `galaxy` or `rain`, spelled exactly |
| `points` | `[]` | for `custom`, 2 to 16 lists `[time, x, y]` of three numbers from 0 to 100, in percent. The first time is 0, each next one is larger, and all are below 100. For every other path, `[]` |

**Reading.** Outer spaces do not count. A blank plan supplies no keys. A name from the row `path`, in any case, supplies that path alone. Everything else is JSON of at most 16384 characters, which may stand in one fence: three backticks, `json` or nothing in any case, the JSON, three backticks. The director fills missing keys from the defaults above. On [Animate 2D](SPEC-engine.md#motion-plans), missing `path`, `size` and `travel` first take the corresponding controls from that step. An unknown key is refused. When JSON holds a key twice, the last one counts. Numbers must be numbers, not texts. An object that is saved as the `plan` counts as its JSON text. A list, a number, `true` and `false` there are read by `motiondirector` as in [every text setting](SPEC-io.md#how-values-are-read), and refused by `animate2d`.

The first of these that applies is the message:

| Problem | Message |
| --- | --- |
| Saved in an `animate2d` step, and neither a text nor an object | Use a motion plan or a path name. |
| Longer than 16384 characters | The motion plan is too long. Keep it under 16 KB. |
| Not JSON | The motion plan needs valid JSON. |
| Not an object, or an unknown key | Use a motion plan with path, x, y, size, travel, tilt, cycles, trail, effect or points. |
| `path` | Choose drift, orbit, figure8, bounce, still or custom. |
| `effect` | Set the motion plan effect to none, fireflies, current, stars, aurora, petals, galaxy or rain. |
| A number, in the order of the table | Set x to a number from 0 to 100. With the name and the limits of the setting, and “a whole number” for `cycles` and `trail`: Set trail to a whole number from 0 to 8. |
| `points` is no list, or not empty beside another path | Only a custom path takes a list of points. |
| The points themselves | Use 2 to 16 [time %, x %, y %] points. Start at 0 and increase time to less than 100. The last part returns to the start. |

### Transition plans

The director writes the five or six keys of the selected transition, in this order.

| Target | Keys and defaults in file order |
| --- | --- |
| `particlemorph` | `{"scatter":83,"duration":8,"playback":"loop","hold":10,"seed":1}` |
| `inktransition` | `{"detail":74,"direction":"right","duration":8,"playback":"loop","hold":6,"seed":42}` |

The same rules for outer spaces, JSON fences, length, repeated keys and numbers apply as for Animate 2D. A transition takes an object or its JSON text. A blank plan means an empty object. A path name alone is not a transition plan. The director fills missing keys from the defaults above. On a [transition step](SPEC-engine.md#particle-morph-and-ink-transition) itself, a missing key takes the step's own setting first, then the default. A value in the plan replaces the corresponding setting entirely. Pictures, the end word, mode, aspect, fit, backdrop and color stay outside the plan.

Check the target first, then the text length and JSON syntax with the same messages as above. Check the keys, then values in the order below. Numeric limits include both ends. Fractions are allowed except for `seed`. JSON numbers must be numeric even when the step would accept a numeric string in a control.

| Problem | Message |
| --- | --- |
| Unknown target | Choose Animate 2D, Particle morph or Ink transition. |
| Particle morph, no object or unknown key | Use scatter, duration, playback, hold or seed for Particle morph. |
| Ink transition, no object or unknown key | Use detail, direction, duration, playback, hold or seed for Ink transition. |
| `duration` outside 1 to 30 | Set the animation length from 1 to 30 seconds. |
| `playback` other than `loop` or `once` | Choose one way or a return loop. |
| `hold` outside 0 to 40 | Set the hold at each end from 0 to 40 percent. |
| `seed` outside 0 to 9999 or fractional | Set the pattern seed to a whole number from 0 to 9999. |
| Particle morph, `scatter` outside 0 to 150 | Set scatter from 0 to 150 percent. |
| Ink transition, `detail` outside 0 to 150 | Set edge detail from 0 to 150 percent. |
| Ink transition, `direction` other than `right`, `left`, `up`, `down` or `center` | Choose an ink direction or spread from the center. |

### Writing a plan

Use two spaces for each level, every value on a line of its own, `": "` behind a key, `\n` between lines and none at the end. A point takes five lines and an empty list is `[]`.

```json
{
  "path": "custom",
  "x": 50,
  "y": 50,
  "size": 42,
  "travel": 18,
  "tilt": 0,
  "cycles": 1,
  "trail": 0,
  "effect": "none",
  "points": [
    [
      0,
      33.5,
      50
    ],
    [
      50,
      60,
      1e-7
    ]
  ]
}
```

A number is read as a double and written with the fewest digits that give that double again, never with `.0`: `50.0` and `5e1` are `50`, and `-0` is `0`. From 0.000001 on it has no exponent. Smaller ones are written like `1.5e-7`, without a zero in the exponent.

Characters are UTF-16 units everywhere on this page. An emoji counts as two.

## Before the request

Check the target after applying any setting override and before any paid request. This check also applies to a director on a conditional path, a director with `onError: "skip"`, and a director whose plan or prompt has yet to arrive. The cost estimate checks the saved target even without a catalog. Accept a name in any case with outer whitespace. Reject an explicit `null`, a blank string, a list, any other non-string, or an unknown name with `invalid-setting`.

Check the target again at the step. Check a direct wire from another Motion director to `plan` for a [matching target](SPEC-engine.md#particle-morph-and-ink-transition). Then check the plan (`invalid-setting`), the prompt and the model in order. The run checks everything it already knows before any paid request, including whether an [individual film control](SPEC-engine.md#director-output-on-a-film-control) would have to read the whole plan.

| Problem | Message | Code |
| --- | --- | --- |
| No prompt, or a blank one | Describe how the subject should move. | `missing-input` |
| No model | Choose a chat model for Motion director. | `no-model` |
| `data:`, then no colon, comma or space up to a comma, or `blob:`, anywhere in the prompt or the model, in any case | Motion director takes text. Connect the picture to the animation step. | `invalid-input` for the prompt, `invalid-setting` for the model |

## The request

A chat request with the model without outer spaces, `temperature` 0 and two messages. There is no output limit, no reasoning effort and no `stream`. A model that takes no temperature gets [none](SPEC-engine.md#settings-that-only-some-models-take).

- `system` gives the rules for one diff of `motion.json` and describes the selected plan. The transition instructions describe only the motion controls for that target. The artwork travels separately. The cases `provider/motion-request` and `provider/transition-director` hold the exact instructions for Animate 2D and the two transitions.
- `user` is the prompt without outer spaces, `\nFile: motion.json\nContent:\n`, the plan as it is written above, and nothing behind it.
- For a model whose id is `gemini`, `google/gemini` or `models/gemini`, or starts with one of these and `-`, the instructions and `\n` stand before all that in `user` too.

## The answer

An answer of more than 16384 characters is refused. Otherwise go through these steps. “Cannot apply” stands for the message “Motion director could not apply this edit. Try a smaller change.”

Words used here:

- **Spaces** are what JavaScript's `trim` takes away: tab, line ends, space, no-break space, `U+1680`, `U+2000` to `U+200A`, `U+2028`, `U+2029`, `U+202F`, `U+205F`, `U+3000` and `U+FEFF`. A **blank** line has nothing else.
- **Mixed line ends.** A text is mixed when it holds a `\r`, and `diff --git `, `--- ` or `@@` stands somewhere at its start or right behind a `\n`, `\r`, `U+2028` or `U+2029`, with a `\n` as the next line end, not a `\r`. In a mixed text only `\n` ends a line, and each `\r` is a character of its line. In every other text `\r\n`, `\r` and `\n` end a line. Ask this again for each text: first the answer, then the diff, and in step 5 below a single hunk.
- **Dots** are a line that is `..`, `...`, `....` or `…` without outer spaces.

### The diff

1. Take away outer spaces. If the answer then starts with `diff --git ` or `--- ` and holds no three backticks, read it as if it stood in a block like the ones below.
2. Take out each block of thinking, the shortest that starts with `>`, spaces and `Reasoning`, goes on to `Reasoned` and ends with the next `seconds`.
3. A line that is three backticks and `diff`, with or without spaces around either, opens a block. The first line after it that is three backticks alone closes it, with any spaces at its end, and with nothing before them or exactly what stood before the backticks that opened the block. The end of the answer closes a block too.
4. The diff is the lines of each block with a `\n` behind every one, and one more `\n` between two blocks.

A diff that is empty or blank is refused: “Motion director returned no diff. Ask for a specific change.”

### One file

Take away outer spaces and cut the diff into lines at `\n` and `\r\n`. It has to be, in this order:

1. `diff --git a/motion.json b/motion.json`, which may be missing
2. `index`, two hexadecimal numbers with `..` between them, and perhaps a space and an octal number, in any case. May be missing
3. `--- a/motion.json` or `--- motion.json`
4. `+++ b/motion.json` or `+++ motion.json`
5. a line that starts with `@@`
6. lines that start with `@@`, with a space, or with one `-` or `+` that no other `-` or `+` follows, empty lines, and `\ No newline at end of file`

Everything else is “Motion director needs a diff for motion.json alone.”

### Hunks

Now read the lines of the diff by the rule of mixed line ends. Outer spaces are still there, but one line end at the end does not count, nor a second one before it.

- Cannot apply: a zero character anywhere. Below a `diff --git` line also a `\r` at the end of the `---` or the `+++` line.
- The `diff --git` line counts as missing when spaces stand before it.
- The plan does not change when spaces stand before the `---` line, or when the first line that is not blank is the `index` line and some context line, with its space in front, would open a block.

A hunk starts at each line that starts with `@@`. That line is `@@` alone, or it starts with `@@ -A,B +C,D @@`, where `,B` and `,D` may be missing and then count as 1. A hunk can be applied only if:

- each of the four numbers has at most 32 digits and is at most 2^53 - 1, and `A` or `C` is 0 only if its length is 0 too;
- each of its lines is a **context** line (starts with a space), a **removed** one (`-`), an **added** one (`+`), or `\ No newline at end of file`. An empty line is none of these;
- `\ No newline at end of file` stands right below one of the others. It gives that line an **end mark**;
- in a diff with an `index` line without a capital letter below its `diff --git` line: it adds or removes something, `B` and `D` are the numbers of its old and new lines unless it starts with a bare `@@`, and only the last of its old and of its new lines has an end mark.

The **old lines** of a hunk are its context and removed lines, the **new lines** its context and added ones, each without its first character. The **line hint** is `A` - 1, or `A` when `B` is 0, and 0 for a bare `@@`.

### Where the hunks go

`file` is the list of the lines of the plan as it is written above. All steps count from the plan before the edit. Try the steps one after another. A step gives a new file, gives nothing, or says that the edit cannot be applied, which ends it. Cannot apply when none gives a file.

Step 1 always comes first. When a line of the diff has an end mark, 2 is next, otherwise 3 and 4. Step 5 is the last.

#### 1. As it stands

Cannot apply when a hunk adds and removes nothing, has no old lines, or has an end mark on an old or new line that is not the last of its kind.

For each hunk from top to bottom, find the places in the file where all its old lines stand one below the other, exactly. An old line with an end mark has to be the last of the file. If a context or added line has one, the last old line has to be the last of the file.

If the first and the last line of the hunk are context lines, and its old and new lines or their end marks differ, find the places of its new lines in the same way. A hunk that stands there is applied already.

- Both together give more than one place: cannot apply.
- One place of the old lines: the hunk goes there. One place of the new lines: it changes nothing.
- No place: the hunk is **missing**. Look for its old lines one by one, each behind the one before. Cannot apply when all are found, but not all right below each other. Then let each old line vote. Wherever it stands in the file, it votes for the place that the hunk would have, if all of the hunk fits into the file there. If one place has the most votes, count the hunk as standing there. Cannot apply when it fits there exactly, which only an end mark can keep from being a place.

Cannot apply when a hunk with a place starts before the end of one above it. When no hunk is missing, this is the new file. Otherwise the step gives nothing.

#### 2. With an end mark

Each hunk goes to the place where its old lines stand exactly, not before the end of the hunk above. Of several, the one nearest to the line hint counts, and the first of two that are equally near. End marks do not matter. The step gives nothing when a hunk has no place.

#### 3. Under other names

This step is for a hunk that calls something otherwise than the file does. It gives nothing unless [names](#names) change an added line.

Each hunk may be moved sideways as a whole, by one number of spaces. That is 0, or a number that makes one of its old lines equal to a line of the file. A line is moved to the right by putting spaces before it, and to the left by taking spaces away. A line that does not start with that many spaces cannot be moved so.

For each such number, start at each line of the file from the end of the hunk above on, and go down the hunk:

- an added line is put in;
- a removed line has to be the next line of the file, and goes;
- a context line that is the next line of the file is kept, and any context line may be passed over as if it were not there.

Of all ways through, one that is not moved sideways goes before the others. Then the one that keeps the most context lines wins, then the one that starts nearest to the line hint, then the one that starts first. If it is still a tie, take the number of spaces found first, going through the old lines and for each through the file. Within one start, take the context lines that come first in the hunk.

The step gives nothing when a hunk has no way through, or has no removed line and keeps no context line. Then the added lines get the names of the file.

#### 4. The changes alone

Here the context lines may be wrong. A hunk goes behind the end of the one above it. The step gives nothing when one of the hunks fails.

A hunk **with removed lines** must have all its changed lines together, with no context line between them.

1. Find the places where the removed lines stand one below the other. Spaces and tabs at both ends and `;` at the end do not count.
2. Of several places, count for each the context lines above the change that are found between the end of the hunk above and the place, and those below it that are found behind it. Look for one after the other, each behind the last one found, and pass over those that are not there. No spaces count here, nor `;` at the end. Dots are left out. The place with the highest count wins. Two with the same count fail.
3. Take the spaces and tabs before the first removed line and those before its line in the file, and cut off what both have in common at the end. What is left of the first is replaced by what is left of the second at the start of each added line that is not empty. The same has to give each removed line the start of its line in the file. A line that does not start with it fails.
4. The added lines get the [names](#names) of the file. The hunk fails when an added line holds a word that would get two names.

A hunk **with added lines only** goes to the lines around it.

1. Go down the hunk. Look for each context line in the file, behind the one found before. The one that is most [alike](#alike) counts, the first of several, if that is 0.91 or more. Dots are left out. The added lines above a context line that is found go right before it. Those below the last one found go right behind it.
2. Go up the hunk in the same way, from the end of the file. Here the added lines go right behind the context line that is found below which they stand, and those above the topmost one found right before it.
3. Both ways, at least one context line and at least half of them have to be found, and each added line has to go to the same place in both. Two added lines may go to different places. Otherwise the hunk fails.

#### 5. Hunk by hunk

This step is only for a diff with mixed line ends and two or more hunks. It reads each hunk, its last line end included, as a text of its own, so a hunk whose lines all end in `\r\n` loses its `\r`. A `\r` at the end of an added line is dropped in any case. The step gives nothing when an added line has one before its end, or when a line is now of none of the four kinds.

Its old lines have to stand in the file exactly, one below the other and not before the end of the hunk above. Its place has to be certain from the old lines that hold a letter, a digit or `_`: exactly one place where all of these stand. Otherwise the step gives nothing.

The result then has to agree with the diff as a whole, read with its mixed line ends. If step 3 finds a way for every hunk, it has to give the same file, whether names changed or not. If it finds none, make a list of the removed lines of all hunks and one of the added lines, and go down the old and the new file together. Lines of the lists are found without spaces and without `;` at the end, and with `"` as `'`. But first, a removed line that the file has exactly stays as it is, and any other one is replaced by the line of the file that it equals in this way, if there is just one.

1. When both files have the same line, go on in both.
2. Otherwise strike the line of the new file from the added lines and go on in the new file.
3. If it is not there, strike the line of the old file, exactly as it is, from the removed lines and go on in the old file.
4. If that is not there either, the step gives nothing.

At the end, strike each added line that the file has and that is also left among the removed ones, exactly, from both. The step gives nothing if a list still has a line.

#### Names

A context line that is spelled otherwise in the file tells how the file calls things. A word is a letter or `_`, then letters, digits and `_`, all ASCII.

For each context line of the hunk but dots, find the line of the file that is most [alike](#alike), from 40 lines above the place of the hunk to 40 below its end, the first of several. If it is more than 0.55 alike and has as many words, each word of the context line that differs gets the name in the same position of that line.

A word with two different names gets none. A word also gets none when its name stands in a removed line and in no added one, while the word itself stands in no removed line. All others are replaced in the added lines, as whole words.

#### Alike

Take all spaces out of both lines, and then `;` at the end. Equal lines are 1 alike, and otherwise a line of less than 4 characters is 0 alike to any other. For the rest it is twice the number of matching characters, divided by the length of both. Matching are the longest piece that both have in common, the one that starts first in the line of the diff and then in that of the file, and in the same way what matches to the left of it and to the right of it. Python's `SequenceMatcher(None, a, b, autojunk=False).ratio()` is that number.

### The new plan

Read the new file as JSON and check, in this order:

| Problem | Message |
| --- | --- |
| Not JSON | Motion director returned invalid JSON. Try a smaller change. |
| No object, or any key of the original plan is missing | Motion director removed a setting. Try a smaller change. |
| Not a [plan](#the-plan) | the message from the table there |
| The file does not have as many colons as the object has keys | Motion director repeated a setting. Try a smaller change. |
| Written out, it is the plan from before | The motion plan did not change. Ask for a specific change. |

How deep lists may lie in lists before a text counts as no JSON is up to the language. Otherwise JSON is meant strictly: no comments, no comma behind the last value, no `NaN`, no `+3`, `03` or `50.`. A number too large for a double is not a number that any setting takes. The plan, written out, is the output `text`.
