package com.blueorca.home

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class TownFlowTest {
    @Test fun canvasLostReplyQueriesOnceAndNeverResubmits() = kotlinx.coroutines.runBlocking {
        val payload = townData("key" to "abc", "type" to "home.save", "expected_version" to 1,
            "args" to townData("layer" to "f1"))
        val calls = mutableListOf<String>()
        val saved = canvasWrite(payload) { path, body ->
            calls.add(path)
            if (body != null) throw java.io.IOException("lost reply")
            townData("ok" to true, "result" to townData("layer" to "f1", "version" to 33))
        }
        assertEquals(33L, saved.getLong("version"))
        assertEquals(listOf("game/action", "game/receipts/abc"), calls)
        calls.clear()
        val rejection = TownFailure(409, "conflict", "VERSION_CONFLICT")
        val failed = runCatching { canvasWrite(payload) { path, _ -> calls.add(path); throw rejection } }
        assertSame(rejection, failed.exceptionOrNull())
        assertEquals(listOf("game/action"), calls)
        payload.put("type", "home.restore")
        val missing = runCatching { canvasWrite(payload) { _, body ->
            if (body != null) throw java.io.IOException()
            throw TownFailure(404, "missing", "RECEIPT_UNKNOWN")
        } }
        assertTrue(missing.exceptionOrNull() is java.io.IOException)
    }

    @Test fun undoLastStrokeDuringSaveSurvivesReceiptButDiscardDoesNot() {
        val source = townData("layer" to "f1", "version" to 1, "size" to 12, "cells" to org.json.JSONArray())
        val receipt = townData("layer" to "f1", "version" to 33)
        for (scenario in listOf("undo", "discard", "failure")) {
            val draft = FrontierDraft(source)
            val drafts = mutableMapOf<String, FrontierDraft>()
            draft.edits[3] = 255L
            draft.updateRegistration(drafts)
            val sent = draft.beginSave()
            draft.edits.remove(3)
            draft.updateRegistration(drafts)
            if (scenario == "discard") drafts.remove("f1")
            if (scenario != "failure") draft.acknowledgeSave(sent, receipt, drafts)
            draft.finishSave(drafts)
            if (scenario == "undo") {
                val pending = drafts.getValue("f1")
                assertEquals(255L, pending.inkAt(3))
                assertEquals(mapOf(3 to 0L), pending.edits.toMap())
            } else assertTrue(drafts.isEmpty())
        }
    }

    @Test fun delayedSavePreservesNewStrokesUndoAndReplacement() {
        val source = townData("layer" to "f1", "version" to 1, "size" to 12,
            "cells" to org.json.JSONArray(), "pixel_origin" to townData("x" to 0, "y" to 0))
        val draft = FrontierDraft(source)
        val drafts = mutableMapOf("f1" to draft)
        draft.edits.putAll(mapOf(0 to 255L, 1 to 511L, 2 to 767L))
        val sent = draft.edits.toMap()
        draft.edits.remove(0)
        draft.edits[1] = 1023L
        draft.edits[3] = 255L
        val receipt = townData("layer" to "f1", "version" to 33)
        draft.acknowledgeSave(sent, receipt, drafts)
        val next = drafts.getValue("f1")
        assertEquals(33L, next.version)
        assertEquals(255L, next.inkAt(0))
        assertEquals(767L, next.inkAt(2))
        assertEquals(mapOf(0 to 0L, 1 to 1023L, 3 to 255L), next.edits.toMap())
        draft.acknowledgeSave(sent, receipt, drafts)
        assertSame(next, drafts["f1"])
        next.acknowledgeSave(next.edits.toMap(), townData("layer" to "f1", "version" to 65), drafts)
        assertTrue(drafts.isEmpty())
    }

    @Test fun twoExpansionsRequireFreshReviewAndMatchDirectMigration() {
        fun canvas(size: Int, version: Long, x: Int, y: Int, ink: Long) = townData(
            "layer" to "f1", "size" to size, "version" to version,
            "pixel_origin" to townData("x" to x, "y" to y),
            "cells" to org.json.JSONArray().put(townData("x" to x, "y" to y, "rgba" to ink)))
        val draft = FrontierDraft(canvas(12, 33, 0, 0, 255)).apply {
            edits[0] = 0L
            edits[143] = 511L
        }
        val first = requireNotNull(draft.expandedTo(canvas(16, 66, 4, 0, 767)))
        first.reviewFor(66).choices[4] = false
        val latest = canvas(20, 99, 6, 2, 1023)
        val moved = requireNotNull(first.expandedTo(latest))
        val direct = requireNotNull(draft.expandedTo(latest))
        assertEquals(mapOf(46 to 0L, 277 to 511L), moved.edits.toMap())
        assertEquals(direct.edits.toMap(), moved.edits.toMap())
        assertEquals(255L, moved.inkAt(46))
        assertEquals(listOf(46), moved.conflicts(FrontierDraft(latest)))
        val drafts = mutableMapOf("f1" to moved)
        val review = moved.reviewFor(99)
        assertTrue(review.choices.isEmpty())
        moved.applyReview(latest, drafts)
        assertSame(moved, drafts["f1"])
        review.choices[46] = true
        moved.applyReview(latest, drafts)
        val merged = drafts.getValue("f1")
        assertEquals(99L, merged.version)
        assertEquals(1023L, merged.inkAt(46))
        assertEquals(direct.edits.toMap(), merged.edits.toMap())
    }

    @Test fun expansionMovesBaselineAndEraserBeforeConflictReview() {
        fun canvas(size: Int, version: Long, x: Int, y: Int, ink: Long) = townData(
            "layer" to "f1", "size" to size, "version" to version,
            "pixel_origin" to townData("x" to x, "y" to y),
            "cells" to org.json.JSONArray().put(townData("x" to x, "y" to y, "rgba" to ink)))
        val draft = FrontierDraft(canvas(12, 33, 0, 0, 255)).apply {
            edits[0] = 0L
            edits[143] = 511L
        }
        val latest = canvas(16, 66, 4, 2, 767)
        val moved = requireNotNull(draft.expandedTo(latest))
        assertEquals(33L, moved.version)
        assertEquals(255L, moved.inkAt(36))
        assertEquals(mapOf(36 to 0L, 223 to 511L), moved.edits.toMap())
        assertEquals(listOf(36), moved.conflicts(FrontierDraft(latest)))
        assertNull(moved.merge(latest))
        assertEquals(mapOf(223 to 511L), requireNotNull(moved.merge(latest, mapOf(36 to false))).edits.toMap())
        assertNull(draft.expandedTo(canvas(16, 66, 5, 0, 255)))
        assertNull(draft.expandedTo(canvas(16, 66, 0, 0, 255).apply { remove("pixel_origin") }))
        assertEquals(2, draft.edits.size)
    }

    @Test fun conflictReviewSurvivesLayerSwitchButExpiresWithServerVersion() {
        fun draft(layer: String) = FrontierDraft(townData("layer" to layer, "version" to 1L,
            "size" to 12, "cells" to org.json.JSONArray())).apply {
            edits.putAll(mapOf(0 to 255L, 1 to 511L))
        }
        val drafts = mapOf("f1" to draft("f1"), "f2" to draft("f2"))
        val first = drafts.getValue("f1").reviewFor(33L)
        first.choices[0] = false
        first.cursor.value = 1
        val second = drafts.getValue("f2").reviewFor(33L)
        assertTrue(second.choices.isEmpty())
        second.choices[0] = true
        val resumed = drafts.getValue("f1").reviewFor(33L)
        assertEquals(false, resumed.choices[0])
        assertEquals(1, resumed.cursor.value)
        val updated = drafts.getValue("f1").reviewFor(65L)
        assertTrue(updated.choices.isEmpty())
        assertEquals(0, updated.cursor.value)
        assertEquals(2, drafts.getValue("f1").edits.size)
        assertEquals(true, second.choices[0])
    }

    @Test fun historyPagesKeepTheCurrentCanvasAndRejectStaleResponses() {
        fun page(range: IntProgression, next: Int?) = townData("layer" to "f1", "version" to 1601L,
            "next_before" to next, "history" to org.json.JSONArray(range.map { townData("sequence" to it) }))
        val first = page(50 downTo 31, 31).put("cells", org.json.JSONArray())
        val second = page(30 downTo 11, 11)
        val middle = requireNotNull(appendCanvasHistory(first, second))
        assertEquals(20, first.rows("history").size)
        assertEquals(11L, middle.getLong("next_before"))
        assertNull(appendCanvasHistory(middle, second))
        val last = page(10 downTo 1, null)
        val full = requireNotNull(appendCanvasHistory(middle, last))
        assertEquals((50 downTo 1).toList(), full.rows("history").map { it.getInt("sequence") })
        assertTrue(full.isNull("next_before"))
        assertSame(first.getJSONArray("cells"), full.getJSONArray("cells"))
        assertNull(appendCanvasHistory(middle, last.put("layer", "f2")))
        assertNull(appendCanvasHistory(middle, last.put("layer", "f1").put("version", 1633L)))
    }

    @Test fun expandedCanvasPreviewUsesCurrentStrideAndServerOffsetOnce() {
        val cells = org.json.JSONArray()
            .put(townData("x" to 0, "y" to 0, "rgba" to 0xffffffffL))
            .put(townData("x" to 11, "y" to 11, "rgba" to 255L))
        val old = townData("size" to 12, "cells" to cells)
        assertEquals(mapOf(0 to 0xffffffffL, 143 to 255L), canvasPixels(old, 12))
        old.put("offset", townData("x" to 4, "y" to 2))
        assertEquals(mapOf(36 to 0xffffffffL, 223 to 255L), canvasPixels(old, 16))
        assertEquals(11, cells.getJSONObject(1).getInt("x"))
        val exterior = townData("size" to 6, "offset" to townData("x" to 2, "y" to 0),
            "cells" to org.json.JSONArray().put(townData("x" to 5, "y" to 5, "rgba" to 511L)))
        assertEquals(mapOf(47 to 511L), canvasPixels(exterior, 8))
    }

    @Test fun historyPreviewRequiresTheSameLiveCanvasVersionAndLayer() {
        val canvas = townData("layer" to "f1", "version" to 99L, "size" to 20)
        val old = townData("sequence" to 1L, "size" to 12)
        val preview = townData("layer" to "f1", "version" to 99L, "blueprint" to old)
        assertSame(old, currentCanvasPreview(canvas, preview))
        assertNull(currentCanvasPreview(canvas.put("version", 131L), preview))
        assertNull(currentCanvasPreview(canvas.put("version", 99L).put("layer", "f2"), preview))
        preview.remove("version")
        assertNull(currentCanvasPreview(canvas.put("layer", "f1"), preview))
    }

    @Test fun acceptingRemoteClearsOnlyReviewedLayerAndRequiresFreshChoicesOnReedit() {
        fun canvas(layer: String, version: Long, ink: Long) = townData("layer" to layer,
            "version" to version, "size" to 12, "cells" to org.json.JSONArray().put(
                townData("x" to 0, "y" to 0, "rgba" to ink)))
        val old = FrontierDraft(canvas("f1", 1, 255)).apply { edits[0] = 0L }
        val other = FrontierDraft(canvas("f2", 1, 255)).apply { edits[1] = 767L }
        val drafts = mutableMapOf("f1" to old, "f2" to other)
        val remote = canvas("f1", 33, 511)
        old.reviewFor(33).choices[0] = false
        old.applyReview(remote, drafts)
        assertFalse(drafts.containsKey("f1"))
        assertTrue(old.edits.isEmpty())
        assertTrue(old.reviewFor(33).choices.isEmpty())
        val next = FrontierDraft(remote).apply { edits[0] = 1023L }
        drafts["f1"] = next
        old.applyReview(remote, drafts)
        val newer = canvas("f1", 65, 767)
        val review = next.reviewFor(65)
        next.applyReview(newer, drafts)
        assertSame(next, drafts["f1"])
        assertEquals(1023L, next.edits[0])
        review.choices[0] = true
        next.applyReview(newer, drafts)
        assertEquals(65L, drafts.getValue("f1").version)
        assertEquals(1023L, drafts.getValue("f1").edits[0])
        assertSame(other, drafts["f2"])
        assertEquals(767L, other.edits[1])
    }

    @Test fun canvasResolvesOnlyExplicitChoicesAndKeepsOtherStrokes() {
        fun layer(version: Long, colors: List<Long>) = townData("layer" to "f1", "version" to version,
            "size" to 12, "cells" to org.json.JSONArray().apply {
                colors.forEachIndexed { x, ink -> put(townData("x" to x, "y" to 0, "rgba" to ink)) }
            })
        val local = FrontierDraft(layer(1, listOf(255L, 511L)))
        local.edits.putAll(mapOf(0 to 0L, 1 to 767L, 2 to 1023L))
        val remote = layer(33, listOf(511L, 255L))
        assertEquals(listOf(0, 1), local.conflicts(FrontierDraft(remote)))
        assertNull(local.merge(remote, mapOf(0 to true)))
        val result = requireNotNull(local.merge(remote, mapOf(0 to true, 1 to false)))
        assertEquals(mapOf(0 to 0L, 2 to 1023L), result.edits.toMap())
        assertEquals(255L, result.inkAt(1))
        assertEquals(33L, result.version)
        assertEquals(3, local.edits.size)
    }

    @Test fun canvasMergePreservesConcurrentArtAndRejectsConflicts() {
        fun canvas(version: Int, ink: Int, side: Int = 12) = townData("layer" to "f1", "version" to version,
            "size" to side, "cells" to org.json.JSONArray().put(townData("x" to 1, "y" to 1, "rgba" to ink)))
        val draft = FrontierDraft(canvas(1, 255))
        draft.edits[2] = 511L
        val latest = canvas(33, 767)
        val merged = requireNotNull(draft.merge(latest))
        assertEquals(33L, merged.version)
        assertEquals(mapOf(2 to 511L), merged.edits.toMap())
        draft.edits[13] = 0L
        assertNull(draft.merge(latest))
        assertEquals(0L, draft.edits[13])
        assertNull(draft.merge(canvas(34, 255, 16)))
        assertNull(draft.merge(canvas(33, 255).put("layer", "b1")))
        draft.edits[13] = 767L
        assertEquals(mapOf(2 to 511L), draft.merge(latest)!!.edits.toMap())
    }

    @Test fun accountRequestsOnlySendRelevantFields() {
        val reset = TownAuth.Reset.payload(" a@b.net ", "abcdefgh", "hidden", " 005400 ")
        assertEquals("005400", reset.getString("code"))
        assertEquals("abcdefgh", reset.getString("new_password"))
        assertFalse(reset.has("password"))
        assertEquals(1, TownAuth.Resend.payload("a@b.net", "hidden", "name", "code").length())
        assertThrows(IllegalArgumentException::class.java) { TownAuth.Register.payload("a@b.net", "1234567", "name", "") }
    }
    @Test fun unreadBoundaryExcludesSelfAndOtherConversations() {
        val feed = TownFeed(JSONObject("""{"items":[{"id":90,"sender":"me"},{"id":62,"sender":"p","seen":true},
            {"id":51,"sender":"p","seen":false},{"id":87,"sender":"other"}],"members":[{"id":"p","name":"P","status":null}]}"""))
        assertEquals(51L, feed.unreadThrough("p"))
        assertNull(feed.unreadThrough("absent"))
        assertNull(feed.members.single().status)
    }
    @Test fun onlyOwnerCanReleaseRewardAndOnlyWorkerCanWithdraw() {
        val post = JSONObject("""{"sender":"a","reward":50,"worker":null}""")
        assertEquals("claim", post.helpAction("b"))
        assertEquals("cancel", post.helpAction("a"))
        post.put("worker", "b")
        assertEquals("pay", post.helpAction("a"))
        assertEquals("withdraw", post.helpAction("b"))
        assertNull(post.helpAction("c"))
        post.put("closed", true)
        assertNull(post.helpAction("a"))
    }
    @Test fun editingDoesNotOverwriteBaseOrChangeRevision() {
        val base = TownBlueprint(3, 9, List(256) { 0 })
        val draft = TownDraft(base).paint(255, 15).paint(0, 7).undo()
        assertEquals(0, base.cells.last())
        val payload = draft.current.payload()
        assertEquals(9, payload.getInt("revision"))
        assertEquals(15, payload.getJSONArray("cells").getInt(255))
        assertEquals(0, payload.getJSONArray("cells").getInt(0))
        assertThrows(IllegalArgumentException::class.java) { TownBlueprint(0, 0, base.cells) }
        assertEquals(base, draft.undo().current)
    }
    @Test fun zoomedMapHandlesEdgeTouchesAndAdjacentPlots() {
        val center = GridPoint(120, 120)
        val camera = TownCamera(TownView(center), center, null, true)
        assertEquals(center, camera.hit(.5f, .5f))
        assertEquals(GridPoint(121, 120), camera.hit(.5f + 16f / 304, .5f))
        val corner = GridPoint(9999,9999)
        assertEquals(corner, TownCamera(TownView(corner), corner, null, true).hit(.999f, .999f))
        assertNull(camera.hit(1f, .5f))
    }
}
