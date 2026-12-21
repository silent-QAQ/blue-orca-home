// Native renderer for the bundled Dafeiyu model. All calls share one EGL context
// and one render thread. No external paths or user-provided model bytes.
#include <jni.h>
#include <GLES2/gl2.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#define PURISM_CORE_IMPLEMENTATION
#include "PurismCoreBundle.h"

#define JNI(name) Java_com_blueorca_home_FishRenderer_##name
#define TEX_COUNT 4

typedef struct {
    void *moc_data, *model_data;
    csmModel *model;
    GLuint program, textures[TEX_COUNT];
    GLint scale, opacity, masking;
    int *order, *params;
    int param_count;
    int has_background;
} Fish;

static void destroy(Fish *fish) {
    if (!fish) return;
    glDeleteTextures(TEX_COUNT, fish->textures);
    glDeleteProgram(fish->program);
    free(fish->order);
    free(fish->params);
    free(fish->model_data);
    free(fish->moc_data);
    free(fish);
}

static void attach(GLuint program, GLenum type, const char *source) {
    GLuint shader = glCreateShader(type);
    glShaderSource(shader, 1, &source, NULL);
    glCompileShader(shader);
    glAttachShader(program, shader);
    glDeleteShader(shader);
}

static int init_gl(Fish *fish) {
    GLuint program = fish->program = glCreateProgram();
    attach(program, GL_VERTEX_SHADER,
        "attribute vec2 pos, uv; uniform vec2 scale; varying vec2 tex;"
        "void main(){ gl_Position=vec4(pos*scale,0.,1.); tex=vec2(uv.x,1.-uv.y); }");
    attach(program, GL_FRAGMENT_SHADER,
        "precision mediump float; varying vec2 tex; uniform sampler2D atlas;"
        "uniform float opacity; uniform bool masking;"
        "void main(){ vec4 c=texture2D(atlas,tex); if(masking && c.a<0.5) discard;"
        "gl_FragColor=c*opacity; }");
    glBindAttribLocation(program, 0, "pos");
    glBindAttribLocation(program, 1, "uv");
    glLinkProgram(program);
    GLint linked = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &linked);
    if (!linked) return 0;
    glUseProgram(program);
    fish->scale = glGetUniformLocation(program, "scale");
    fish->opacity = glGetUniformLocation(program, "opacity");
    fish->masking = glGetUniformLocation(program, "masking");
    glEnableVertexAttribArray(0);
    glEnableVertexAttribArray(1);
    glEnable(GL_BLEND);
    // BitmapFactory decodes premultiplied RGBA.
    glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
    glGenTextures(TEX_COUNT, fish->textures);
    return glGetError() == GL_NO_ERROR;
}

JNIEXPORT jlong JNICALL JNI(create)(JNIEnv *env, jobject self, jbyteArray data, jobjectArray ids) {
    Fish *fish = calloc(1, sizeof(Fish));
    if (!fish) return 0;
    int size = (*env)->GetArrayLength(env, data);
    if (posix_memalign(&fish->moc_data, csmAlignofMoc, size)) goto fail;
    (*env)->GetByteArrayRegion(env, data, 0, size, fish->moc_data);
    csmMoc *moc = csmReviveMocInPlace(fish->moc_data, size);
    if (!moc) goto fail;
    unsigned length = csmGetSizeofModel(moc);
    if (posix_memalign(&fish->model_data, csmAlignofModel, length)) goto fail;
    csmModel *m = fish->model = csmInitializeModelInPlace(moc, fish->model_data, length);
    if (!m) goto fail;
    int count = csmGetDrawableCount(m);
    fish->order = calloc(count, sizeof(int));
    fish->param_count = (*env)->GetArrayLength(env, ids);
    fish->params = calloc(fish->param_count, sizeof(int));
    if (!fish->order || !fish->params) goto fail;
    for (int i = 0; i < count; i++) {
        int texture = csmGetDrawableTextureIndices(m)[i];
        if (texture < 0 || texture >= TEX_COUNT) goto fail;
    }
    for (int i = 0; i < fish->param_count; i++) {
        jstring id = (*env)->GetObjectArrayElement(env, ids, i);
        const char *name = (*env)->GetStringUTFChars(env, id, NULL);
        if (!name) goto fail;
        int j = 0;
        while (j < csmGetParameterCount(m) && strcmp(csmGetParameterIds(m)[j], name)) j++;
        (*env)->ReleaseStringUTFChars(env, id, name);
        (*env)->DeleteLocalRef(env, id);
        if (j == csmGetParameterCount(m)) goto fail;
        fish->params[i] = j;
    }
    if (init_gl(fish)) return (jlong)(intptr_t)fish;
fail:
    destroy(fish);
    return 0;
}

JNIEXPORT void JNICALL JNI(bindTexture)(JNIEnv *env, jobject self, jlong handle, jint index) {
    Fish *fish = (Fish *)(intptr_t)handle;
    if ((unsigned)index >= TEX_COUNT) return;
    glBindTexture(GL_TEXTURE_2D, fish->textures[index]);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    if (index == 3) fish->has_background = 1;
}

static void mesh(Fish *fish, int i) {
    csmModel *m = fish->model;
    glBindTexture(GL_TEXTURE_2D, fish->textures[csmGetDrawableTextureIndices(m)[i]]);
    glUniform1f(fish->opacity, csmGetDrawableOpacities(m)[i]);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, csmGetDrawableVertexPositions(m)[i]);
    glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, 0, csmGetDrawableVertexUvs(m)[i]);
    glDrawElements(GL_TRIANGLES, csmGetDrawableIndexCounts(m)[i], GL_UNSIGNED_SHORT,
                   csmGetDrawableIndices(m)[i]);
}

JNIEXPORT jboolean JNICALL JNI(draw)(JNIEnv *env, jobject self, jlong handle, jint w, jint h, jfloatArray values) {
    Fish *fish = (Fish *)(intptr_t)handle;
    csmModel *m = fish->model;
    if ((*env)->GetArrayLength(env, values) != fish->param_count || w <= 0 || h <= 0) return JNI_FALSE;
    jfloat *v = (*env)->GetFloatArrayElements(env, values, NULL);
    if (!v) return JNI_FALSE;
    float *params = csmGetParameterValues(m);
    for (int i = 0; i < fish->param_count; i++) params[fish->params[i]] = v[i];
    (*env)->ReleaseFloatArrayElements(env, values, v, JNI_ABORT);
    csmResetDrawableDynamicFlags(m);
    csmUpdateModel(m);
    int count = csmGetDrawableCount(m);
    const int *orders = csmGetRenderOrders(m);
    for (int i = 0; i < count; i++) {
        if ((unsigned)orders[i] >= (unsigned)count) return JNI_FALSE;
        fish->order[orders[i]] = i;
    }
    glViewport(0, 0, w, h);
    glClear(GL_COLOR_BUFFER_BIT);
    if (fish->has_background) {
        static const GLfloat pos[] = {-1.f,-1.f, 1.f,-1.f, -1.f,1.f, 1.f,1.f};
        static const GLfloat uv[] = {0.f,1.f, 1.f,1.f, 0.f,0.f, 1.f,0.f};
        glDisable(GL_STENCIL_TEST);
        glBindTexture(GL_TEXTURE_2D, fish->textures[3]);
        glUniform1f(fish->opacity, 1.f);
        glUniform1i(fish->masking, 0);
        glUniform2f(fish->scale, 1.f, 1.f);
        glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, pos);
        glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, 0, uv);
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    }
    // Fit the visible idle silhouette (symmetric margins for turning and breathing).
    float unit = fminf(w / 1.02f, h / 1.26f);
    glUniform2f(fish->scale, 2 * unit / w, 2 * unit / h);
    int previous = -1;
    for (int k = 0; k < count; k++) {
        int i = fish->order[k];
        if (!(csmGetDrawableDynamicFlags(m)[i] & csmIsVisible)) continue;
        // Eyes and mouth use single-source alpha cutouts. Share the stencil
        // between consecutive meshes clipped to the same source.
        if (csmGetDrawableMaskCounts(m)[i]) {
            int mask = csmGetDrawableMasks(m)[i][0];
            glEnable(GL_STENCIL_TEST);
            if (mask != previous) {
                glClear(GL_STENCIL_BUFFER_BIT);
                glStencilFunc(GL_ALWAYS, 1, 0xff);
                glStencilOp(GL_KEEP, GL_KEEP, GL_REPLACE);
                glColorMask(0, 0, 0, 0);
                glUniform1i(fish->masking, 1);
                mesh(fish, mask);
                glUniform1i(fish->masking, 0);
                glColorMask(1, 1, 1, 1);
                glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);
                glStencilFunc(GL_EQUAL, 1, 0xff);
                previous = mask;
            }
        } else glDisable(GL_STENCIL_TEST);
        mesh(fish, i);
    }
    return glGetError() == GL_NO_ERROR;
}

JNIEXPORT void JNICALL JNI(release)(JNIEnv *env, jobject self, jlong handle) {
    destroy((Fish *)(intptr_t)handle);
}
