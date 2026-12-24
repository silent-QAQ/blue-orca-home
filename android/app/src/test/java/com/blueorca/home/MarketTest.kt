package com.blueorca.home

import com.blueorca.home.ffi.initializeStorage
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.net.URL
import java.net.URLDecoder

class MarketTest {
    @get:Rule val temp = TemporaryFolder()

    @Test fun searchCannotInjectQueryParametersAndKeepsPublicIds() {
        val text = "温柔 & +#?sort=new"
        val url = URL(PersonaQuery(text, "func", "title", 2).url())
        val params = url.query.split("&").associate {
            it.substringBefore("=") to URLDecoder.decode(it.substringAfter("="), "UTF-8")
        }
        assertEquals(text, params["q"])
        assertEquals("func", params["market"])
        assertEquals("title", params["sort"])
        assertEquals("2", params["page"])
        val response = JSONObject("""{"success":true,"data":{"total":16,"items":[
            {"id":45,"public_id":"upload-42","title":"测试","tags":["群聊","安静"]}]}}""")
        val page = MarketApi.parsePage(response)
        assertEquals(16, page.total)
        assertEquals("upload-42", page.cards.single().id)
        assertEquals(listOf("群聊", "安静"), page.cards.single().tags)
    }

    @Test fun failedOrMismatchedDetailsAndOversizedPromptsAreNotImported() {
        assertThrows(IllegalStateException::class.java) {
            MarketApi.parsePage(JSONObject("""{"success":false,"message":"请求失败"}"""))
        }
        assertThrows(IllegalStateException::class.java) {
            MarketApi.parseDetail("a", JSONObject("""{"success":true,"data":{"public_id":"b","prompt":"x"}}"""))
        }
        val card = PersonaPreview("测试", "云".repeat(22_000))
        assertThrows(IllegalStateException::class.java) { card.create(card.title) }
        assertNull(PersonaPreview("测试", "x".repeat(65_536)).problem("🐋".repeat(80)))
    }

    @Test fun importThroughCoreDoesNotOverwriteLocalPersonaOrChangeSession() = runBlocking {
        val path = temp.root.absolutePath
        initializeStorage(path)
        suspend fun call(request: JSONObject) = JSONObject(orcaCall(path, request))
        val old = call(chatRequest("put_persona", "name" to "同名", "prompt" to "原文")).getString("id")
        val session = call(chatRequest("put_session", "title" to "测试会话",
            "persona_id" to old, "isolated" to true)).getString("id")
        val data = JSONObject().put("public_id", old).put("id", old).put("op", "trash")
            .put("title", "同名").put("prompt", "第一行\n第二行\n").put("meta", JSONObject().put("id", old))
        val card = MarketApi.parseDetail(old, JSONObject().put("success", true).put("data", data))
        val added = call(card.create(card.title)).getString("id")
        assertNotEquals(old, added)
        val snapshot = call(chatRequest("snapshot"))
        val prompts = snapshot.getJSONArray("personas").rows { it.getString("id") to it.getString("prompt") }.toMap()
        assertEquals("原文", prompts[old])
        assertEquals(card.prompt, prompts[added])
        val current = snapshot.getJSONArray("sessions").rows { it }.single { it.getString("id") == session }
        assertEquals(old, current.getString("persona_id"))
    }
}
