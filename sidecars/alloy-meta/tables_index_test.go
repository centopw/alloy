package main

import (
	"bytes"
	"encoding/json"
	"io"
	"strconv"
	"strings"
	"testing"

	"github.com/rs/zerolog"
	"go.mau.fi/mautrix-meta/pkg/messagix/table"
	waTypes "go.mau.fi/whatsmeow/types"
)

func newBenchMessenger() *Messenger {
	return newMessenger(zerolog.Nop(), newWriter(io.Discard), defaultSettings())
}

func assertIndexInvariants(t *testing.T, m *Messenger) {
	t.Helper()
	if len(m.msgHeap) != len(m.messages) {
		t.Fatalf("heap len %d != messages len %d", len(m.msgHeap), len(m.messages))
	}
	for i, meta := range m.msgHeap {
		if meta.heapIndex != i {
			t.Fatalf("heap[%d] (%s) has heapIndex=%d", i, meta.id, meta.heapIndex)
		}
		if got := m.messages[meta.id]; got != meta {
			t.Fatalf("messages[%q] mismatch for heap[%d]", meta.id, i)
		}
		if i > 0 {
			parent := (i - 1) / 2
			if m.msgHeap[parent].TimestampMs > meta.TimestampMs {
				t.Fatalf("min-heap property violated: parent[%d]=%d > child[%d]=%d",
					parent, m.msgHeap[parent].TimestampMs, i, meta.TimestampMs)
			}
		}
	}
	threadCount := 0
	for threadKey, list := range m.messagesByThread {
		if threadKey < 0 {
			t.Fatalf("negative threadKey %d present in messagesByThread", threadKey)
		}
		if len(list) == 0 {
			t.Fatalf("empty slice left in messagesByThread for thread %d", threadKey)
		}
		for i, meta := range list {
			if meta.ThreadKey != threadKey {
				t.Fatalf("messagesByThread[%d][%d] has ThreadKey=%d", threadKey, i, meta.ThreadKey)
			}
			if got := m.messages[meta.id]; got != meta {
				t.Fatalf("messagesByThread[%d][%d] (%s) not in m.messages", threadKey, i, meta.id)
			}
			if i > 0 && list[i-1].TimestampMs > meta.TimestampMs {
				t.Fatalf("messagesByThread[%d] not sorted: %d > %d",
					threadKey, list[i-1].TimestampMs, meta.TimestampMs)
			}
			threadCount++
		}
	}
	expectedThreadCount := 0
	for _, meta := range m.messages {
		if meta.ThreadKey >= 0 {
			expectedThreadCount++
		}
	}
	if threadCount != expectedThreadCount {
		t.Fatalf("messagesByThread total %d != non-negative messages %d", threadCount, expectedThreadCount)
	}
}

func TestRememberMessageEvictsOldestAtCapacity(t *testing.T) {
	m := newBenchMessenger()
	// Insert out-of-order timestamps so the oldest entry is not the first inserted.
	m.rememberMessageLocked("middle", &msgMeta{ThreadKey: 1, TimestampMs: 10000})
	m.rememberMessageLocked("oldest", &msgMeta{ThreadKey: 2, TimestampMs: 5})
	for i := range maxIndexedMessages - 2 {
		id := "msg-" + strconv.Itoa(i)
		m.rememberMessageLocked(id, &msgMeta{
			ThreadKey:   int64((i % 10) + 1),
			TimestampMs: int64(100 + i),
		})
	}
	if len(m.messages) != maxIndexedMessages {
		t.Fatalf("got %d messages, want %d", len(m.messages), maxIndexedMessages)
	}
	assertIndexInvariants(t, m)

	// One more insert must evict "oldest" (TimestampMs 5), not "middle" or "msg-0".
	m.rememberMessageLocked("newest", &msgMeta{ThreadKey: 1, TimestampMs: 99999})
	if len(m.messages) != maxIndexedMessages {
		t.Fatalf("got %d messages after eviction, want %d", len(m.messages), maxIndexedMessages)
	}
	if _, exists := m.messages["oldest"]; exists {
		t.Fatal("expected oldest message (TimestampMs=5) to be evicted")
	}
	if _, exists := m.messages["middle"]; !exists {
		t.Fatal("expected middle message to remain")
	}
	if _, exists := m.messages["newest"]; !exists {
		t.Fatal("expected newest message to be indexed")
	}
	assertIndexInvariants(t, m)

	// Next insert evicts "msg-0" (TimestampMs 100).
	m.rememberMessageLocked("newest-2", &msgMeta{ThreadKey: 1, TimestampMs: 100000})
	if _, exists := m.messages["msg-0"]; exists {
		t.Fatal("expected msg-0 (TimestampMs=100) to be evicted next")
	}
	assertIndexInvariants(t, m)
}

func TestRememberMessageDuplicateIDOverwrite(t *testing.T) {
	m := newBenchMessenger()
	m.rememberMessageLocked("m1", &msgMeta{ThreadKey: 10, TimestampMs: 100, Text: "v1"})
	m.rememberMessageLocked("m2", &msgMeta{ThreadKey: 10, TimestampMs: 200, Text: "other"})
	// Overwrite m1 with a newer timestamp and a different thread key.
	m.rememberMessageLocked("m1", &msgMeta{ThreadKey: 20, TimestampMs: 300, Text: "v2"})

	if len(m.messages) != 2 {
		t.Fatalf("expected 2 messages, got %d", len(m.messages))
	}
	if m.messages["m1"].Text != "v2" || m.messages["m1"].TimestampMs != 300 {
		t.Fatalf("unexpected overwritten meta: %+v", m.messages["m1"])
	}
	if got := m.newestMessageAtOrBeforeLocked(10, 500); got != "m2" {
		t.Fatalf("thread 10 newest = %q, want m2", got)
	}
	if got := m.newestMessageAtOrBeforeLocked(20, 500); got != "m1" {
		t.Fatalf("thread 20 newest = %q, want m1", got)
	}
	assertIndexInvariants(t, m)

	// Overwrite m1 again with an earlier timestamp in the same thread.
	m.rememberMessageLocked("m1", &msgMeta{ThreadKey: 20, TimestampMs: 50, Text: "v3"})
	if m.msgHeap[0].id != "m1" {
		t.Fatalf("expected heap root to be m1 (ts=50), got %s (ts=%d)", m.msgHeap[0].id, m.msgHeap[0].TimestampMs)
	}
	assertIndexInvariants(t, m)
}

func TestForgetMessageAndEmptyThreadCleanup(t *testing.T) {
	m := newBenchMessenger()
	m.threads[7] = &threadInfo{Key: 7, Type: table.ONE_TO_ONE}

	// Include duplicate timestamps in the same thread to verify pointer-exact removal.
	m.rememberMessageLocked("a", &msgMeta{ThreadKey: 7, TimestampMs: 100})
	m.rememberMessageLocked("b", &msgMeta{ThreadKey: 7, TimestampMs: 100})
	m.rememberMessageLocked("e2ee-1", &msgMeta{ThreadKey: -1, ChatID: "e2ee:1@s.whatsapp.net", TimestampMs: 50})
	assertIndexInvariants(t, m)

	if _, ok := m.messagesByThread[-1]; ok {
		t.Fatal("ThreadKey -1 should not be inserted into messagesByThread")
	}

	// Deleting "a" via deletedLocked must leave "b" intact.
	if evt := m.deletedLocked(7, "a"); evt == nil {
		t.Fatal("expected delete event for a")
	}
	if got := m.newestMessageAtOrBeforeLocked(7, 100); got != "b" {
		t.Fatalf("expected b to remain newest after deleting a, got %q", got)
	}
	assertIndexInvariants(t, m)

	// Deleting the final message in thread 7 must remove the empty slice from messagesByThread.
	m.forgetMessageLocked("b")
	if _, ok := m.messagesByThread[7]; ok {
		t.Fatal("expected empty thread 7 entry to be removed from messagesByThread")
	}
	if got := m.newestMessageAtOrBeforeLocked(7, 1000); got != "" {
		t.Fatalf("expected empty result after all messages deleted, got %q", got)
	}
	assertIndexInvariants(t, m)

	// Deleting e2ee-1 (ThreadKey -1) cleans up heap and map.
	m.forgetMessageLocked("e2ee-1")
	if len(m.messages) != 0 || len(m.msgHeap) != 0 {
		t.Fatalf("expected empty indexes, got messages=%d heap=%d", len(m.messages), len(m.msgHeap))
	}
	// Idempotent on missing id.
	m.forgetMessageLocked("does-not-exist")
}

func TestNewestMessageAtOrBeforeBoundaries(t *testing.T) {
	m := newBenchMessenger()
	m.rememberMessageLocked("neg", &msgMeta{ThreadKey: 1, TimestampMs: -5})
	m.rememberMessageLocked("zero", &msgMeta{ThreadKey: 1, TimestampMs: 0})
	m.rememberMessageLocked("t300", &msgMeta{ThreadKey: 1, TimestampMs: 300})
	m.rememberMessageLocked("t100", &msgMeta{ThreadKey: 1, TimestampMs: 100})
	m.rememberMessageLocked("t200a", &msgMeta{ThreadKey: 1, TimestampMs: 200})
	m.rememberMessageLocked("t200b", &msgMeta{ThreadKey: 1, TimestampMs: 200})
	m.rememberMessageLocked("other-thread", &msgMeta{ThreadKey: 2, TimestampMs: 250})
	assertIndexInvariants(t, m)

	cases := []struct {
		name      string
		threadKey int64
		ts        int64
		want      string
	}{
		{"negative ts", 1, -1, ""},
		{"negative thread", -1, 500, ""},
		{"unknown thread", 999, 500, ""},
		{"exact zero", 1, 0, "zero"},
		{"between zero and 100", 1, 99, "zero"},
		{"exact 100", 1, 100, "t100"},
		{"between 100 and 200", 1, 150, "t100"},
		{"exact 200 returns newest tie", 1, 200, "t200b"},
		{"between 200 and 300", 1, 299, "t200b"},
		{"exact 300", 1, 300, "t300"},
		{"after all", 1, 9999, "t300"},
		{"other thread isolation", 2, 249, ""},
		{"other thread match", 2, 250, "other-thread"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := m.newestMessageAtOrBeforeLocked(tc.threadKey, tc.ts); got != tc.want {
				t.Fatalf("newestMessageAtOrBeforeLocked(%d, %d) = %q, want %q",
					tc.threadKey, tc.ts, got, tc.want)
			}
		})
	}

	// Thread containing only negative timestamps must still return "" for non-negative ts.
	m.rememberMessageLocked("only-neg", &msgMeta{ThreadKey: 3, TimestampMs: -10})
	if got := m.newestMessageAtOrBeforeLocked(3, 100); got != "" {
		t.Fatalf("expected empty string for negative-only thread, got %q", got)
	}
}

func TestEnsureE2EEChatDirectLookupAndJIDAdoption(t *testing.T) {
	var out bytes.Buffer
	m := newMessenger(zerolog.Nop(), newWriter(&out), defaultSettings())

	const key int64 = 123456789
	m.threads[key] = &threadInfo{
		Key:  key,
		Type: table.ENCRYPTED_OVER_WA_GROUP,
		Name: "Encrypted Group",
	}

	// Before adoption, chatID uses jidForThread (MessengerServer). Incoming group message reveals GroupServer.
	adoptedJID := waTypes.NewJID(strconv.FormatInt(key, 10), waTypes.GroupServer)
	wantChatID := "e2ee:" + adoptedJID.String()

	got := m.ensureE2EEChat(adoptedJID, true, "Encrypted Group")
	if got != wantChatID {
		t.Fatalf("ensureE2EEChat returned %q, want %q", got, wantChatID)
	}
	if m.threads[key].JID != adoptedJID {
		t.Fatalf("thread JID not adopted: got %v, want %v", m.threads[key].JID, adoptedJID)
	}

	lines := strings.Split(strings.TrimSpace(out.String()), "\n")
	if len(lines) != 2 {
		t.Fatalf("expected 2 events (chat_removed, chat_upserted), got %d: %s", len(lines), out.String())
	}
	var removed, upserted struct {
		Event map[string]any `json:"event"`
	}
	if err := json.Unmarshal([]byte(lines[0]), &removed); err != nil {
		t.Fatalf("unmarshal removed event: %v", err)
	}
	if err := json.Unmarshal([]byte(lines[1]), &upserted); err != nil {
		t.Fatalf("unmarshal upserted event: %v", err)
	}
	if removed.Event["type"] != "chat_removed" {
		t.Fatalf("first event type = %v, want chat_removed", removed.Event["type"])
	}
	if removed.Event["remote_chat_id"] != "e2ee:"+jidForThread(key).String() {
		t.Fatalf("first event remote_chat_id = %v, want %q", removed.Event["remote_chat_id"], "e2ee:"+jidForThread(key).String())
	}
	if upserted.Event["type"] != "chat_upserted" {
		t.Fatalf("second event type = %v, want chat_upserted", upserted.Event["type"])
	}

	// Second call with the same JID hits the direct lookup and emits no further events.
	out.Reset()
	if got := m.ensureE2EEChat(adoptedJID, true, "Encrypted Group"); got != wantChatID {
		t.Fatalf("second ensureE2EEChat returned %q, want %q", got, wantChatID)
	}
	if out.Len() != 0 {
		t.Fatalf("expected no events on repeat ensureE2EEChat, got: %s", out.String())
	}
}

func BenchmarkRememberMessageAtCapacity(b *testing.B) {
	m := newBenchMessenger()
	for i := range maxIndexedMessages {
		id := "msg-" + strconv.Itoa(i)
		m.rememberMessageLocked(id, &msgMeta{
			ThreadKey:   int64(i % 50),
			ChatID:      strconv.Itoa(i % 50),
			TimestampMs: int64(i + 1),
		})
	}
	b.ReportAllocs()
	b.ResetTimer()
	for i := range b.N {
		seq := maxIndexedMessages + i
		id := "msg-" + strconv.Itoa(seq)
		m.rememberMessageLocked(id, &msgMeta{
			ThreadKey:   int64(seq % 50),
			ChatID:      strconv.Itoa(seq % 50),
			TimestampMs: int64(seq + 1),
		})
	}
}

func BenchmarkNewestMessageAtOrBefore(b *testing.B) {
	m := newBenchMessenger()
	for i := range maxIndexedMessages {
		id := "msg-" + strconv.Itoa(i)
		m.rememberMessageLocked(id, &msgMeta{
			ThreadKey:   int64(i % 50),
			ChatID:      strconv.Itoa(i % 50),
			TimestampMs: int64(i + 1),
		})
	}
	b.ReportAllocs()
	b.ResetTimer()
	for i := range b.N {
		threadKey := int64(i % 50)
		ts := int64(2500 + (i % 2500))
		if got := m.newestMessageAtOrBeforeLocked(threadKey, ts); got == "" {
			b.Fatalf("expected non-empty message id for thread %d at ts %d", threadKey, ts)
		}
	}
}

func BenchmarkEnsureE2EEChat(b *testing.B) {
	m := newBenchMessenger()
	const numThreads = 500
	for i := range numThreads {
		key := int64(100000 + i)
		m.threads[key] = &threadInfo{
			Key:  key,
			Type: table.ENCRYPTED_OVER_WA_ONE_TO_ONE,
		}
	}
	targetKey := int64(100000 + numThreads - 1)
	jid := jidForThread(targetKey)
	b.ReportAllocs()
	b.ResetTimer()
	for range b.N {
		if got := m.ensureE2EEChat(jid, false, "Target"); got == "" {
			b.Fatal("expected non-empty chat id")
		}
	}
}
