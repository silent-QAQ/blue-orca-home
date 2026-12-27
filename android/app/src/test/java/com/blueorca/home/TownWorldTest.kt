package com.blueorca.home

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class TownWorldTest {
    @Test fun characterSpriteMustAdvertisePngAnd32PixelDimensions() {
        val data = ByteArray(33)
        data[11] = 13
        byteArrayOf(0x89.toByte(), 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a)
            .copyInto(data, destinationOffset = 0)
        byteArrayOf(0x49, 0x48, 0x44, 0x52).copyInto(data, destinationOffset = 12)
        data[19] = 32
        data[23] = 32
        assertTrue(isTownSpritePng(data))
        assertFalse(isTownSpritePng(data.copyOf(24)))
        assertFalse(isTownSpritePng(data.clone().apply { this[0] = 0 }))
        assertFalse(isTownSpritePng(data.clone().apply { this[23] = 31 }))
        data[19] = 33
        assertFalse(isTownSpritePng(data))
    }

    @Test fun spriteStreamsAreBoundedAndLocalChoicesAreScoped() {
        val data = ByteArray(TOWN_SPRITE_MAX)
        assertArrayEquals(data, readTownSprite(data.inputStream()))
        assertThrows(IllegalArgumentException::class.java) {
            readTownSprite((data + 1.toByte()).inputStream())
        }
        val key = townSpriteKey("https://a/", "alice")
        assertEquals(key, townSpriteKey("https://a", "alice"))
        assertNotEquals(key, townSpriteKey("https://b", "alice"))
        assertNotEquals(key, townSpriteKey("https://a", "bob"))
    }

    @Test fun cameraAtJunctionAndWorldLimits() {
        val view = TownView(GridPoint(120, 120))
        assertEquals(setOf(GridPoint(0, 0), GridPoint(1, 0), GridPoint(0, 1), GridPoint(1, 1)), view.chunks.toSet())
        assertEquals(GridPoint(120, 120), view.hit(480, 284))
        assertNull(view.hit(480, 27))
        assertNull(view.hit(960, 28))
        assertEquals(GridPoint(0, 0), TownView(GridPoint(0, 0)).hit(0, 28))
        val edge = TownView(GridPoint(9999, 9999))
        assertEquals(GridPoint(9999, 9999), edge.hit(959, 539))
        assertEquals(listOf(GridPoint(82, 83), GridPoint(83, 83)), edge.chunks)
    }

    @Test fun cornerChunkUsesActualRowWidthAndRejectsIncompleteData() {
        val data = JSONObject("""{"world_id":"bay","chunk_x":83,"chunk_y":83,"width":40,"height":40,
            "decorations":[{"x":9999,"y":9999,"kind":28}]}""")
        val pos = GridPoint(83, 83)
        val tiles = JSONArray(List(1600) { if (it == 1599) 6 else 0 })
        data.put("tiles", tiles)
        val chunk = TownChunk.parse(data, "bay", pos)
        val last = GridPoint(9999, 9999)
        assertEquals(6, chunk.tile(last))
        assertEquals(28, chunk.decorations[last])
        data.put("tiles", JSONArray())
        assertThrows(IllegalArgumentException::class.java) { TownChunk.parse(data, "bay", pos) }
    }

    @Test fun snapshotSeparatesFarmProduceAndInterior() {
        val map = TownWorld.parse(JSONObject("""{
          "id":"alice","now":5000,"ox":100,"oy":100,"x":108,"y":108,
          "sprite":"own-sprite",
          "farm":{"fields":{"109,108":{"wet":true,"plant":{"crop":0,"ready":5050}}},
              "bag":[{"id":"lot","crop":0,"expires":7100}],"income":17},
          "crops":[{"id":0,"name":"水稻","wet":true,"price":15,"seed":6,"seconds":120,"multiplier":2}],
          "room":{"x":12,"y":14,"layer":-1,"cells":null,"objects":[{"kind":"柜","x":8,"y":2}]},
          "near":[{"id":"bob","name":"Bob","x":110,"y":108,"ox":100,"oy":100,
              "sprite":"peer-sprite","online":true,"fields":null}],
          "economy":{"daily_cap":5000},"costs":{"0,5":6},"terrain":null
        }"""))
        val f = map.self.fields.getValue(GridPoint(109, 108))
        assertEquals(50L, f.ready - map.now)
        assertTrue(f.wet)
        val c = map.crops.getValue(map.bag.single().crop)
        assertEquals(30, c.price * c.multiplier)
        assertEquals(2100L, map.bag.single().expires - map.now)
        assertEquals(GridPoint(108, 108), map.self.position)
        assertEquals("own-sprite", map.self.sprite)
        assertEquals("peer-sprite", map.plots.first { it.id == "bob" }.sprite)
        assertEquals("柜", map.room?.furniture?.get(GridPoint(8, 2)))
        assertEquals(-1, map.room?.layer)
    }
}
