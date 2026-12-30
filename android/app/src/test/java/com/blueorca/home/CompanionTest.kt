package com.blueorca.home

import org.junit.Assert.*
import org.junit.Test

class CompanionTest {
    @Test fun repeatedReversalsOnly() {
        val shake=ShakePattern()
        for (i in 0..14) assertFalse(shake.sample(i*100L,14f,0f,0f))
        assertFalse(shake.sample(2000,0f,-15f,0f))
        assertFalse(shake.sample(2010,0f,14f,0f))
        assertFalse(shake.sample(2300,0f,12f,0f))
        assertFalse(shake.sample(2400,0f,-13f,0f))
        assertFalse(shake.sample(2500,0f,14f,0f))
        assertTrue(shake.sample(2600,0f,-12f,0f))
        assertFalse(shake.sample(2700,0f,13f,0f))
    }
    @Test fun ambiguousFramesAndInterruptedEvidenceStayQuiet() {
        assertNull(classifyExpression(FloatArray(7)))
        assertNull(classifyExpression(floatArrayOf(8f,Float.NaN,0f,0f,0f,0f,0f)))
        val happy=classifyExpression(floatArrayOf(0f,0f,0f,7f,0f,0f,0f))
        assertEquals(Expression.Happy,happy)
        val gate=MoodGate()
        assertEquals("joy",gate.observe(happy,0))
        assertNull(gate.observe(happy,60000))
        assertNull(gate.observe(Expression.Sad,120000))
        assertNull(gate.observe(null,180000))
        assertNull(gate.observe(Expression.Sad,240000))
        assertEquals("comfort",gate.observe(Expression.Sad,300000))
        assertNull(gate.observe(Expression.Neutral,360000))
        assertEquals("surprise",gate.observe(Expression.Surprise,420000))
    }
    @Test fun faceAlignmentReversesScaleRotationAndTranslation() {
        val ref=floatArrayOf(38.2946f,51.6963f,73.5318f,51.5014f,56.0252f,71.7366f,41.5493f,92.3655f,70.7299f,92.2041f)
        val portrait=FloatArray(10) { if (it%2==0) 300-2*ref[it+1] else 12+2*ref[it-1] }
        val m=checkNotNull(alignment(portrait))
        for (i in 0..8 step 2) for (j in 0..1) {
            assertEquals(ref[i+j].toDouble(),m[3*j]*portrait[i]+m[3*j+1]*portrait[i+1]+m[3*j+2],.0001)
        }
        assertNull(alignment(FloatArray(10)))
    }
    @Test fun touchAndMotionCoverDifferentBodyRegions() {
        val touch=FishTouch()
        assertEquals("dance",touch.gesture(400,800,200f,570f,0f,0f,120,60))
        assertEquals("hop",touch.gesture(400,800,200f,440f,0f,-125f,500,100))
        val ids=(listOf("ParamBodyAngleY","ParamAngleZ2")+extras).toTypedArray()
        assertEquals(ids.size,ids.distinct().size)
        val frame=FloatArray(ids.size)
        fishDefaults.single { it.id=="wave" }.applyTo(ids,frame,.25)
        for (channel in listOf("ParamBodyAngleX","@rightArm","@stride","Param80","Param76","Param84"))
            assertNotEquals(channel,0f,frame[ids.indexOf(channel)],.001f)
        assertTrue(frame[ids.indexOf("@rightArm")]>frame[ids.indexOf("@leftArm")])
        assertEquals(fishDefaults,decodeActions(encodeActions(fishDefaults)))
    }
    @Test fun onlyUniqueExactTargetsCanOpenDirectly() {
        assertNull(openName("别打开微信")); assertNull(openName("打开微信然后发消息"))
        assertEquals("微信",openName("请帮我打开 微信。"))
        val list=listOf(LauncherItem("微信","com.tencent.mm","Main"),LauncherItem("微信","unrelated","Main"),
            LauncherItem("音乐","player.a","Main"),LauncherItem("音乐","player.b","Main"))
        assertEquals("com.tencent.mm",launcherMatches(list,"WeChat",true).single().pkg)
        assertNull(launcherMatches(list,"音乐",true).singleOrNull())
        assertNull(launcherMatches(list,"音",true).singleOrNull())
        assertEquals(2,launcherMatches(list,"音",false).size)
    }
}
