import { describe, expect, it } from 'vitest';
import { continueList, indentListLines } from './listEdit';

describe('indentListLines', () => {
  it('indents unordered and ordered list items by 2 spaces and keeps the caret on the same text', () => {
    expect(indentListLines('- item', 6, 6, 'indent')).toEqual({ text: '  - item', start: 8, end: 8 });
    expect(indentListLines('* item', 2, 6, 'indent')).toEqual({ text: '  * item', start: 4, end: 8 });
    expect(indentListLines('+ item', 0, 0, 'indent')).toEqual({ text: '  + item', start: 2, end: 2 });
    expect(indentListLines('1. first', 5, 5, 'indent')).toEqual({ text: '  1. first', start: 7, end: 7 });
    expect(indentListLines('2) second', 3, 9, 'indent')).toEqual({ text: '  2) second', start: 5, end: 11 });
  });

  it('indents an already indented list item one further level', () => {
    expect(indentListLines('  - nested', 6, 6, 'indent')).toEqual({ text: '    - nested', start: 8, end: 8 });
  });

  it('indents an empty list item that has a trailing space', () => {
    expect(indentListLines('- ', 2, 2, 'indent')).toEqual({ text: '  - ', start: 4, end: 4 });
  });

  it('outdents indented list items by one level and clamps caret inside removed spaces', () => {
    expect(indentListLines('    - deep', 10, 10, 'outdent')).toEqual({ text: '  - deep', start: 8, end: 8 });
    expect(indentListLines('  - item', 4, 8, 'outdent')).toEqual({ text: '- item', start: 2, end: 6 });
    expect(indentListLines('  - item', 1, 1, 'outdent')).toEqual({ text: '- item', start: 0, end: 0 });
    expect(indentListLines(' - odd', 3, 6, 'outdent')).toEqual({ text: '- odd', start: 2, end: 5 });
  });

  it('returns null when outdenting list items already at level 0 so Shift+Tab can move focus', () => {
    expect(indentListLines('- item', 6, 6, 'outdent')).toBeNull();
    expect(indentListLines('1. first', 0, 8, 'outdent')).toBeNull();
    expect(indentListLines('- one\n- two', 0, 11, 'outdent')).toBeNull();
  });

  it('returns null outside list lines so Tab keeps normal focus movement', () => {
    expect(indentListLines('', 0, 0, 'indent')).toBeNull();
    expect(indentListLines('plain prose', 5, 5, 'indent')).toBeNull();
    expect(indentListLines('*italic*', 3, 3, 'indent')).toBeNull();
    expect(indentListLines('-5 degrees', 2, 2, 'indent')).toBeNull();
    expect(indentListLines('---', 3, 3, 'indent')).toBeNull();
    expect(indentListLines('1.5 meters', 4, 4, 'indent')).toBeNull();
    expect(indentListLines('  indented prose', 6, 6, 'outdent')).toBeNull();
  });

  it('applies indent and outdent to every list line in a multi-line selection and preserves selection text', () => {
    const text = '- one\nplain\n- two\n- three';
    // Select from "one" on line 1 through "tw" on line 3.
    const start = text.indexOf('one');
    const end = text.indexOf('two') + 2;
    const indented = indentListLines(text, start, end, 'indent')!;
    expect(indented.text).toBe('  - one\nplain\n  - two\n- three');
    expect(indented.text.slice(indented.start, indented.end)).toBe('one\nplain\n  - tw');

    // Outdenting the same selection restores the original text and selection.
    const outdented = indentListLines(indented.text, indented.start, indented.end, 'outdent')!;
    expect(outdented).toEqual({ text, start, end });
  });

  it('outdents only lines that have indentation in a mixed-level selection', () => {
    const text = '- root\n  - child';
    const result = indentListLines(text, 2, text.length, 'outdent')!;
    expect(result.text).toBe('- root\n- child');
    expect(result.text.slice(result.start, result.end)).toBe('root\n- child');
  });

  it('does not include the following line when a selection ends right after a newline', () => {
    const text = '- one\n- two';
    const result = indentListLines(text, 0, 6, 'indent')!;
    expect(result.text).toBe('  - one\n- two');
    expect(result.text.slice(result.start, result.end)).toBe('- one\n');
  });

  it('accepts a backwards selection', () => {
    const result = indentListLines('- one\n- two', 11, 2, 'indent')!;
    expect(result.text).toBe('  - one\n  - two');
    expect(result.text.slice(result.start, result.end)).toBe('one\n  - two');
  });
});

describe('continueList', () => {
  it('continues unordered lists with the same indent and bullet', () => {
    expect(continueList('- one', 5, 5)).toEqual({ text: '- one\n- ', start: 8, end: 8 });
    expect(continueList('  * two', 7, 7)).toEqual({ text: '  * two\n  * ', start: 12, end: 12 });
    expect(continueList('    + three', 11, 11)).toEqual({ text: '    + three\n    + ', start: 18, end: 18 });
  });

  it('continues ordered lists with the next number and same delimiter', () => {
    expect(continueList('1. first', 8, 8)).toEqual({ text: '1. first\n2. ', start: 12, end: 12 });
    expect(continueList('9. ninth', 8, 8)).toEqual({ text: '9. ninth\n10. ', start: 13, end: 13 });
    expect(continueList('  3) third', 10, 10)).toEqual({ text: '  3) third\n  4) ', start: 16, end: 16 });
  });

  it('splits a list item when pressed in the middle of the line', () => {
    expect(continueList('- hello world', 7, 7)).toEqual({
      text: '- hello\n-  world',
      start: 10,
      end: 10,
    });
  });

  it('replaces a selection on a list line and continues the list', () => {
    expect(continueList('1. alpha beta', 9, 13)).toEqual({
      text: '1. alpha \n2. ',
      start: 13,
      end: 13,
    });
  });

  it('removes the marker on an empty list item to end the list', () => {
    expect(continueList('- one\n- ', 8, 8)).toEqual({ text: '- one\n', start: 6, end: 6 });
    expect(continueList('  - one\n  - ', 12, 12)).toEqual({ text: '  - one\n', start: 8, end: 8 });
    expect(continueList('1. first\n2. ', 12, 12)).toEqual({ text: '1. first\n', start: 9, end: 9 });
    expect(continueList('- ', 2, 2)).toEqual({ text: '', start: 0, end: 0 });
    expect(continueList('-   ', 4, 4)).toEqual({ text: '', start: 0, end: 0 });
  });

  it('returns null outside list items or when the caret is before the marker ends', () => {
    expect(continueList('plain text', 10, 10)).toBeNull();
    expect(continueList('', 0, 0)).toBeNull();
    expect(continueList('- item', 0, 0)).toBeNull();
    expect(continueList('- item', 1, 1)).toBeNull();
    expect(continueList('  - item', 2, 2)).toBeNull();
    expect(continueList('*bold*', 6, 6)).toBeNull();
  });
});
