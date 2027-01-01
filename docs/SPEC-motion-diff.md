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
- **Mixed line ends.** An answer is mixed when it holds a `\r`, and `diff --git `, `--- `, `@@` or `*** Begin Patch` stands somewhere at its start or right behind a `\n`, `\r`, `U+2028` or `U+2029`, with a `\n` as the next line end, not a `\r`. In a mixed answer only `\n` ends a line, and each `\r` is a character of its line. In every other answer `\r\n`, `\r` and `\n` end a line.
- **Dots** are a line that is `..`, `...`, `....` or `…` without outer spaces.

### The diff

1. Take away outer spaces. If the answer then starts with `diff --git ` or `--- ` and holds no three backticks, read it as if it stood in a block like the ones below.
2. Take out each block of thinking, the shortest that starts with `>`, spaces and `Reasoning`, goes on to `Reasoned` and ends with the next `seconds`.
3. A line that is three backticks and `diff`, with or without spaces around either, opens a block. The first line after it that is three backticks alone closes it, with any spaces at its end, and with nothing before them or exactly what stood before the backticks that opened the block. The end of the answer ends a block too. The diff is **closed** if such a line closes its last block. It is not if the answer ends first, and not if step 1 had to add the block.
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

Cannot apply: a zero character anywhere, or spaces in front of `diff --git`. In front of `---` they do no harm.

`\r\n` and `\n` end a line, also side by side. There are two exceptions: a `\r` somewhere that no `\n` follows, and a hunk that removes and adds the same line with another line end. With either, only `\n` ends a line of the diff, and each `\r` is a character of its line, except in the lines up to the first `@@` and in those that start with `@@`.

A hunk starts at each line that starts with `@@`. That line is `@@` alone, perhaps with spaces behind it, or it starts with `@@ @@` or with `@@ -A,B +C,D @@`, where `,B` and `,D` may be missing and then count as 1. What follows does not count. A hunk can be applied only if:

- each of the four numbers has at most 32 digits and is below 2^53, and `A` or `C` is 0 only if its length is 0 too;
- each of its lines is a **context** line (starts with a space), a **removed** one (`-`), an **added** one (`+`), or `\ No newline at end of file`. Empty lines at its end do not count. Elsewhere one counts as an empty context line, unless `\ No newline at end of file` is the next line that is not empty;
- `\ No newline at end of file` stands right below one of the others. It gives that line an **end mark**. Of the old lines only the last may have one, and of the new lines only the last;
- it adds or removes something, and has old lines;
- its numbers fit. In a diff with an `index` line in small letters below a `diff --git` line, `B` and `D` are the numbers of old and new lines. Otherwise this matters only for the last hunk of a diff that is not closed, when the hunk ends with an added or a removed line. It is **cut off** when old or new lines are missing, not the same number of both, and neither are too many.

The **old lines** of a hunk are its context and removed lines, the **new lines** its context and added ones, each without its first character. The **line hint** is the line `A`, or the one behind it when `,B` is `,0`. A hunk without numbers has none.

### Where the hunks go

`file` is the list of the lines of the plan as it is written above. Everything is looked up in the plan before the edit. Try step 1. It gives the new file when all hunks have a place. Otherwise step 2 places all of them again. The line end behind the last line does not matter.

#### 1. As it stands

For each hunk from top to bottom, find the places in the file where its old lines stand one below the other, exactly. When an old or a new line has an end mark, the last old line has to be the last of the file.

If the first and the last line of the hunk are context lines, and its old and new lines or their end marks differ, find the places of its new lines in the same way. A hunk that stands there is applied already and changes nothing.

- Of a hunk without numbers, places above the end of the hunk before it do not count if it has others.
- More than one place, old and new together: cannot apply.
- No place, and the hunk ends with blank context lines: leave out the fewest of these with which the old lines are the last of the file. The hunk goes there.
- Still no place: the hunk is **missing**. Cannot apply when its old lines can be found one by one, each behind the one before, but with a gap. Then let each old line vote. Wherever it stands in the file, it votes for the place that the hunk would have, if all of the hunk fits into the file there. Cannot apply when several places have the most votes, or when the old lines stand at the one with the most, which only an end mark can keep from being a place. Otherwise the hunk counts as standing there. Without a vote, skip it.

Cannot apply when a hunk starts before the end of the one above it, or when it is there [twice](#twice). Cannot apply when a hunk is missing and the diff has an end mark, also one behind a lone `\r`.

#### 2. With other lines around

Here the context lines may be wrong. Only the changes of a hunk, from the first to the last, have to stand below the changes of the hunk above. Cannot apply when one hunk has no place.

A hunk whose old lines stand at its line hint, exactly, goes there. Every other hunk goes through these checks:

1. Compare lines without spaces and tabs at both ends and without `;` at the end. Cannot apply when the new lines stand in the file one below the other, and the old lines do not. For a hunk with removed lines, this counts only if its first and last line are context lines with a letter or digit.
2. Look for it [under other names](#under-other-names), then by its [removed](#removed-lines) or [added](#added-lines) lines.
3. Cannot apply when a hunk with numbers points elsewhere: there is a place up to 3 lines from the line hint, further from the place found than the hunk has old lines. Every old line is more than 0.55 [alike](#alike) the one there, and one with a letter or digit differs at most in its words.
4. The added lines get the [names](#names) of the file. Cannot apply when the change is there [twice](#twice). Take the file from the first to the last context line with a known place, if they are outside the change. After a search by removed lines, only the context lines right beside the change that equal their lines in the file have one.

A **word** is a letter or `_`, then letters, digits and `_`, all ASCII.

**Moving sideways.** Take the spaces and tabs before the first old line that is not blank and those before its line in the file, and cut off what both have in common at the end. What is left of the first is replaced by what is left of the second at the start of each added line that is not empty. The same has to give each line that was compared the start of its line in the file. A line that does not start with it has no place.

##### Under other names

Compare as in check 1, and take all places where the old lines stand in this way:

- a removed line equals the line there;
- a context line equals it too, or differs only in words and equals no other line of the file;
- a word always has the same other name, and at most two words have one. A word may also keep its own;
- a line with a letter or digit equals the line there;
- the old lines can be moved sideways.

This needs a context line and exactly one place. When a context line stands between the changes, an added line has to use one of the words with another name.

##### Removed lines

The changed lines have to stand together, with no context line between them. Find the places where the removed lines stand one below the other, compared as in check 1.

Of several places, count for each the context lines above the change that are found between the end of the hunk above and the place, and those below it that are found behind it. Look for one after the other, each behind the last one found, and pass over those that are not there. No spaces count here, nor `;` at the end. Dots are left out. The place with the highest count wins. Of two with the same count, the one where the removed lines stand exactly wins. If there is no such place, or several, the hunk fails. Then move the added lines sideways.

The place also fails when the lines have [changed elsewhere](#changed-elsewhere), or when the context tells of another point of the path. Look at the context lines with a letter or digit, but not at dots, and compare them without spaces and `;`. A line is **near** if it stands on its side of the place, up to 2n + 3 lines away, where n is how far it is from the change in the hunk. A line above the change is **elsewhere** if it is in the file once, above the place, and it is not near or is indented less than the place. Also, a line between it and the place has to be indented less than the place, no more than the context line, and be more than a closing bracket. The place fails if a context line is elsewhere and no other one is near.

##### Added lines

A hunk without removed lines goes to the lines around it.

1. Go down the hunk. Look for each context line in the file, below the changes of the hunk above and behind the line found before. The one that is most [alike](#alike) counts, the first of several, if that is 0.91 or more. Dots are left out. The added lines above a context line that is found go right before it. Those below the last one found go right behind it.
2. Go up the hunk in the same way, from the end of the file. Here the added lines go right behind the context line that is found below which they stand, and those above the topmost one found right before it.
3. Both ways, at least one context line and at least half of them have to be found, and each added line has to go to the same place in both.
4. Of the next context line above and below an added line, one has to be found at the same line both ways, right beside the place.
5. The lines must not have [changed elsewhere](#changed-elsewhere).

##### Changed elsewhere

Compare as in check 1. For a place of the hunk, count its old lines with a letter or digit that stand where they should. The edit fails if another place, at least as far away as the hunk has old lines, counts more than each place nearer than that, and each removed line is more than 0.55 [alike](#alike) the line there.

#### Twice

Put the new lines in place of the old ones. If these new lines already stand in the file somewhere, one below the other, at a place that overlaps the old lines but also reaches above or below them, the edit may be in the file already. This counts only for a hunk with added lines.

For a hunk without removed lines, two more signs count: the added lines above its first or below its last context line stand right there in the file. Or each block of added lines has several lines, one of them with a letter or digit, and stands between the context lines or right beside them, compared as in check 1.

#### Names

A context line that is spelled otherwise in the file tells how the file calls things.

First find the line of the file for each context line. Go down from each change, and up from it. The next context line is expected at the next line of the file. If the check before found its line, and not more than 3 lines further, that is its line. Otherwise, if it has a letter or digit, it is the line most [alike](#alike), the first of several, from the expected one up to 3 lines further, if it is more than 0.55 alike. Without one, go on with the same expected line, and look one line further for the next. Going down comes first.

Now compare each old line with its line. With as many words in both, each word is called what stands in the same position. Otherwise a word that is in both keeps its name there.

A word counts on its own as a key with a colon behind it, in quotes, and as neither. Without a name for one use, the names of its other uses count.

Look at each word of the added lines that the old lines have too, except those of a removed line that equals its line in the file as in check 1:

- no name, or only its own: it stays. Without a name it has to be somewhere in the file;
- one other name that the edit removes and does not add: it stays too;
- one other name: it gets this name, as a whole word, and must not be anywhere in the file itself.

Otherwise, or with several names, cannot apply.

#### Alike

Take all spaces out of both lines, and then `;` at the end. Equal lines are 1 alike, and otherwise a line of less than 4 characters is 0 alike to any other. For the rest it is twice the number of matching characters, divided by the length of both. Matching are the longest piece that both have in common, the one that starts first in the line of the diff and then in that of the file, and in the same way what matches to the left of it and to the right of it. Python's `SequenceMatcher(None, a, b, autojunk=False).ratio()` is that number.

#### What may differ

Patchling knows a few more rules. They only matter for these answers, and a port may refuse or apply such an answer instead:

- a `\r` in the middle of a line, or empty lines that end in `\r\n` among others that end in `\n`;
- text behind `@@ @@`, which nanoodle-js takes for the block that the hunk is in;
- context lines that follow an empty line, below a hunk that has all its lines already. nanoodle-js leaves them out.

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
