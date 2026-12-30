// Each renderer owns its EGL context. Inspection runs without a GL context.
#include <jni.h>
#include <GLES2/gl2.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#define PURISM_CORE_IMPLEMENTATION
#include "PurismCoreBundle.h"

#define JNI(name) Java_com_blueorca_home_FishRenderer_##name
#define TEX_COUNT 12

typedef struct {
    void *moc_data, *model_data;
    csmModel *model;
    GLuint program, textures[TEX_COUNT], patches[8];
    GLint scale, offset, opacity, masking, dye, uvbox;
    float *bounds;
    int *order, *params, *colors;
    float width, height, cx, cy;
    int param_count, builtin;
    signed char *limbs;
    GLint joint;
    float pose[4];
} Fish;

static void destroy(Fish *fish) {
    if (!fish) return;
    if (fish->textures[0]) glDeleteTextures(TEX_COUNT, fish->textures);
    if (fish->patches[0]) glDeleteTextures(8,fish->patches);
    free(fish->limbs);
    free(fish->bounds);
    if (fish->program) glDeleteProgram(fish->program);
    free(fish->colors);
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
        "attribute vec2 pos, uv; uniform vec2 scale,offset; uniform vec4 uvbox; varying vec2 tex;"
        "uniform vec4 joint;"
        "void main(){ vec2 p=pos-joint.xy;"
        "vec2 q=mat2(joint.z,joint.w,-joint.w,joint.z)*p+joint.xy;"
        "gl_Position=vec4((q-offset)*scale,0.,1.); tex=(vec2(uv.x,1.-uv.y)-uvbox.xy)*uvbox.zw; }");
    attach(program, GL_FRAGMENT_SHADER,
        "precision mediump float; varying vec2 tex; uniform sampler2D atlas;"
        "uniform float opacity; uniform bool masking; uniform vec4 dye;"
        "void main(){ vec4 c=texture2D(atlas,tex); if(masking && c.a<0.5) discard;"
        "if(dye.a>0.){float l=dot(c.rgb,vec3(.3,.55,.15));"
        "float s=smoothstep(.72*c.a,c.a+.0001,l);"
        "c.rgb=mix(c.rgb,mix(dye.rgb*min(l*1.65,c.a),dye.rgb*c.a,s)+s*(1.-dye.rgb)*.28*c.a,.93);"
        "if(dye.a>1.5) c.rgb*=.84+.16*smoothstep(-.1,.1,sin(480.*(tex.x+tex.y)));}"
        "gl_FragColor=c*opacity; }");
    glBindAttribLocation(program, 0, "pos");
    glBindAttribLocation(program, 1, "uv");
    glLinkProgram(program);
    GLint linked = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &linked);
    if (!linked) return 0;
    glUseProgram(program);
    fish->joint = glGetUniformLocation(program, "joint");
    fish->scale = glGetUniformLocation(program, "scale");
    fish->offset = glGetUniformLocation(program, "offset");
    fish->dye = glGetUniformLocation(program, "dye");
    fish->uvbox = glGetUniformLocation(program, "uvbox");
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

static Fish *load_model(JNIEnv *env, jbyteArray data, int textures) {
    if (textures < 1 || textures > TEX_COUNT) return NULL;
    Fish *fish = calloc(1, sizeof(Fish));
    if (!fish) return 0;
    int size = (*env)->GetArrayLength(env, data);
    if (size < 1024 || size > 16*1024*1024) goto fail;
    if (posix_memalign(&fish->moc_data, csmAlignofMoc, size)) goto fail;
    (*env)->GetByteArrayRegion(env, data, 0, size, fish->moc_data);
    if (!csmHasMocConsistency(fish->moc_data, size)) goto fail;
    csmMoc *moc = csmReviveMocInPlace(fish->moc_data, size);
    if (!moc) goto fail;
    unsigned length = csmGetSizeofModel(moc);
    if (!length || length > 64*1024*1024) goto fail;
    if (posix_memalign(&fish->model_data, csmAlignofModel, length)) goto fail;
    csmModel *m = fish->model = csmInitializeModelInPlace(moc, fish->model_data, length);
    if (!m) goto fail;
    int count = csmGetDrawableCount(m);
    if (count <= 0 || count > 4096 || csmGetParameterCount(m)>2048 ||
        csmGetPartCount(m)>2048 || csmGetOffscreenCount(m)>0) goto fail;
    for (int i = 0; i < count; i++) {
        if ((unsigned)csmGetDrawableTextureIndices(m)[i] >= (unsigned)textures) goto fail;
        for (int j=0; j<csmGetDrawableMaskCounts(m)[i]; j++) {
            int mask=csmGetDrawableMasks(m)[i][j];
            if (mask < -1 || mask >= count) goto fail;
        }
    }
    csmVector2 canvas, origin;
    float ppu;
    csmReadCanvasInfo(m, &canvas, &origin, &ppu);
    if (!(ppu > 0 && canvas.X > 0 && canvas.Y > 0)) goto fail;
    fish->width=canvas.X/ppu; fish->height=canvas.Y/ppu;
    fish->cx=(canvas.X*.5f-origin.X)/ppu; fish->cy=(origin.Y-canvas.Y*.5f)/ppu;
    if (!isfinite(fish->width+fish->height+fish->cx+fish->cy)) goto fail;
    return fish;
fail:
    destroy(fish);
    return NULL;
}

JNIEXPORT jobjectArray JNICALL Java_com_blueorca_home_AvatarProbe_inspect(
    JNIEnv *env, jobject self, jbyteArray data, jint textures) {
    Fish *fish = load_model(env, data, textures);
    if (!fish) return NULL;
    csmModel *m=fish->model;
    int n=csmGetParameterCount(m), p=csmGetPartCount(m), d=csmGetDrawableCount(m);
    jobjectArray out=(*env)->NewObjectArray(env,n+p+d,(*env)->FindClass(env,"java/lang/String"),NULL);
    for (int i=0; out && i<n+p+d; i++) {
        const char *id=i<n ? csmGetParameterIds(m)[i] :
            i<n+p ? csmGetPartIds(m)[i-n] : csmGetDrawableIds(m)[i-n-p];
        char key[67]={i<n?'P':i<n+p?'G':'D',':'};
        size_t len=strnlen(id,64);
        if (len>=64) { out=NULL; break; }
        memcpy(key+2,id,len);
        for (size_t j=2;j<len+2;j++) if ((unsigned char)key[j]>126 || key[j]<32) key[j]='_';
        jstring text=(*env)->NewStringUTF(env,key);
        if (!text) { out=NULL; break; }
        (*env)->SetObjectArrayElement(env,out,i,text);
        (*env)->DeleteLocalRef(env,text);
    }
    destroy(fish);
    return out;
}

JNIEXPORT jlong JNICALL JNI(create)(JNIEnv *env, jobject self, jbyteArray data, jobjectArray ids, jint textures, jboolean builtin) {
    Fish *fish=load_model(env,data,textures);
    if (!fish) return 0;
    csmModel *m=fish->model;
    int count=csmGetDrawableCount(m);
    if (builtin) {
        fish->builtin=1;
        fish->width=1.06f; fish->height=1.38f; fish->cx=0; fish->cy=.05f;
        fish->limbs=calloc(count, sizeof(*fish->limbs));
        if (!fish->limbs) goto fail;
        for (int i=0;i<count;i++) {
            const char *id=csmGetDrawableIds(m)[i];
            if (strncmp(id,"ArtMesh",7)) continue;
            int k=atoi(id+7);
            // Rotate sleeve, forearm and hand together around the shoulder.
            if (k>=85 && k<=87) fish->limbs[i]=-1;
            if (k>=88 && k<=90) fish->limbs[i]=1;
            if (k==67 || k==68) fish->limbs[i]=k==67 ? -2 : 2;
        }
    }
    fish->order = calloc(count, sizeof(int));
    fish->colors = calloc(count, sizeof(int));
    fish->bounds = calloc(count,4*sizeof(float));
    fish->param_count = (*env)->GetArrayLength(env, ids);
    fish->params = calloc(fish->param_count, sizeof(int));
    if (!fish->order || !fish->params || !fish->colors || !fish->bounds) goto fail;
    for (int i=0;i<count;i++) {
        float x0=1,y0=1,x1=0,y1=0;
        const csmVector2 *uv=csmGetDrawableVertexUvs(m)[i];
        for (int j=0;j<csmGetDrawableVertexCounts(m)[i];j++) {
            x0=fminf(x0,uv[j].X); x1=fmaxf(x1,uv[j].X);
            y0=fminf(y0,1-uv[j].Y); y1=fmaxf(y1,1-uv[j].Y);
        }
        float *b=fish->bounds+i*4;
        b[0]=x0; b[1]=y0;
        b[2]=1.f/fmaxf(.00001f,x1-x0); b[3]=1.f/fmaxf(.00001f,y1-y0);
    }
    for (int i = 0; i < fish->param_count; i++) {
        jstring id = (*env)->GetObjectArrayElement(env, ids, i);
        const char *name = (*env)->GetStringUTFChars(env, id, NULL);
        if (!name) goto fail;
        int j = 0;
        while (j < csmGetParameterCount(m) && strcmp(csmGetParameterIds(m)[j], name)) j++;
        (*env)->ReleaseStringUTFChars(env, id, name);
        (*env)->DeleteLocalRef(env, id);
        fish->params[i] = j == csmGetParameterCount(m) ? -1 : j;
    }
    if (init_gl(fish)) return (jlong)(intptr_t)fish;
fail:
    destroy(fish);
    return 0;
}

JNIEXPORT void JNICALL JNI(dress)(JNIEnv *env,jobject self,jlong handle,jobjectArray keys,jintArray dyes) {
    Fish *fish=(Fish *)(intptr_t)handle;
    csmModel *m=fish->model;
    int n=csmGetDrawableCount(m), p=csmGetPartCount(m), size=(*env)->GetArrayLength(env,keys);
    if (size!=(*env)->GetArrayLength(env,dyes)) return;
    memset(fish->colors,0,n*sizeof(int));
    for (int k=0;k<size;k++) {
        jstring key=(*env)->GetObjectArrayElement(env,keys,k);
        const char *name=(*env)->GetStringUTFChars(env,key,NULL);
        if (!name) return;
        jint color=0;
        (*env)->GetIntArrayRegion(env,dyes,k,1,&color);
        if (strlen(name)>2) for (int i=0;i<n;i++) {
            if (*name=='D') {
                if (!strcmp(csmGetDrawableIds(m)[i],name+2)) fish->colors[i]=color;
            } else {
                int j=csmGetDrawableParentPartIndices(m)[i];
                for (int depth=0;j>=0 && j<p && depth<p;depth++,j=csmGetPartParentPartIndices(m)[j]) {
                    if (!strcmp(csmGetPartIds(m)[j],name+2)) { fish->colors[i]=color; break; }
                }
            }
        }
        (*env)->ReleaseStringUTFChars(env,key,name);
        (*env)->DeleteLocalRef(env,key);
    }
}

JNIEXPORT void JNICALL JNI(bindTexture)(JNIEnv *env, jobject self, jlong handle, jint index) {
    Fish *fish = (Fish *)(intptr_t)handle;
    if ((unsigned)index >= TEX_COUNT+8) return;
    if (index>=TEX_COUNT && !fish->patches[0]) glGenTextures(8,fish->patches);
    glBindTexture(GL_TEXTURE_2D, index<TEX_COUNT ? fish->textures[index] : fish->patches[index-TEX_COUNT]);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
}

JNIEXPORT void JNICALL JNI(clearPatches)(JNIEnv *env,jobject self,jlong handle) {
    Fish *fish=(Fish *)(intptr_t)handle;
    glDeleteTextures(8,fish->patches);
    memset(fish->patches,0,sizeof fish->patches);
}

static void mesh(Fish *fish, int i) {
    csmModel *m = fish->model;
    int c=fish->colors[i];
    if (c==-1) return;
    if (c<=-2 && c>=-9) {
        glBindTexture(GL_TEXTURE_2D,fish->patches[-c-2]);
        glUniform4fv(fish->uvbox,1,fish->bounds+4*i);
        c=0;
    } else {
        glBindTexture(GL_TEXTURE_2D, fish->textures[csmGetDrawableTextureIndices(m)[i]]);
        glUniform4f(fish->uvbox,0,0,1,1);
    }
    if (fish->builtin) {
        int limb=fish->limbs[i];
        if (limb) {
            int leg=abs(limb)==2;
            float side=limb<0 ? -1.f : 1.f;
            float a=side*fish->pose[leg ? 2 : (limb>0)];
            glUniform4f(fish->joint,side*(leg?.047f:.078f),leg?-.30f:.018f,cosf(a),sinf(a));
        } else glUniform4f(fish->joint,0,0,1,0);
    }
    glUniform4f(fish->dye, ((c>>16)&255)/255.f, ((c>>8)&255)/255.f, (c&255)/255.f, c>>24);
    glUniform1f(fish->opacity, csmGetDrawableOpacities(m)[i]);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, csmGetDrawableVertexPositions(m)[i]);
    glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, 0, csmGetDrawableVertexUvs(m)[i]);
    glDrawElements(GL_TRIANGLES, csmGetDrawableIndexCounts(m)[i], GL_UNSIGNED_SHORT,
                   csmGetDrawableIndices(m)[i]);
}

JNIEXPORT jboolean JNICALL JNI(draw)(JNIEnv *env, jobject self, jlong handle, jint w, jint h, jfloatArray values, jint top) {
    Fish *fish = (Fish *)(intptr_t)handle;
    csmModel *m = fish->model;
    if ((*env)->GetArrayLength(env, values) != fish->param_count || w <= 0 || h <= 0) return JNI_FALSE;
    jfloat *v = (*env)->GetFloatArrayElements(env, values, NULL);
    if (!v) return JNI_FALSE;
    float *params = csmGetParameterValues(m);
    for (int i = 0; i < fish->param_count; i++) {
        int j=fish->params[i];
        if (j>=0) params[j]=isfinite(v[i]) ? fmaxf(csmGetParameterMinimumValues(m)[j],
            fminf(v[i],csmGetParameterMaximumValues(m)[j])) : csmGetParameterDefaultValues(m)[j];
    }
    if (fish->builtin && fish->param_count>=4) memcpy(fish->pose,v+fish->param_count-4,sizeof fish->pose);
    (*env)->ReleaseFloatArrayElements(env, values, v, JNI_ABORT);
    csmResetDrawableDynamicFlags(m);
    csmUpdateModel(m);
    int count = csmGetDrawableCount(m);
    const int *orders = csmGetRenderOrders(m);
    for (int i = 0; i < count; i++) {
        if ((unsigned)orders[i] >= (unsigned)count) return JNI_FALSE;
        fish->order[orders[i]] = i;
    }
    glUseProgram(fish->program);
    // Fit the visible idle silhouette (symmetric margins for turning and breathing).
    float unit = fminf(w / fish->width, (h-top) / fish->height);
    glUniform4f(fish->joint,0,0,1,0);
    glUniform2f(fish->offset,fish->cx,fish->cy+top/(2.f*unit)-fish->pose[3]);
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
            int masks=csmGetDrawableMaskCounts(m)[i];
            if (masks!=1 || mask<0 || mask != previous) {
                glClear(GL_STENCIL_BUFFER_BIT);
                glStencilFunc(GL_ALWAYS, 1, 0xff);
                glStencilOp(GL_KEEP, GL_KEEP, GL_REPLACE);
                glColorMask(0, 0, 0, 0);
                glUniform1i(fish->masking, 1);
                for (int j=0;j<masks;j++) {
                    int index=csmGetDrawableMasks(m)[i][j];
                    if (index>=0) mesh(fish,index);
                }
                glUniform1i(fish->masking, 0);
                glColorMask(1, 1, 1, 1);
                glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);
                previous = masks==1 ? mask : -1;
            }
            glStencilFunc((csmGetDrawableConstantFlags(m)[i]&csmIsInvertedMask)?GL_NOTEQUAL:GL_EQUAL,1,0xff);
        } else glDisable(GL_STENCIL_TEST);
        mesh(fish, i);
    }
    return glGetError() == GL_NO_ERROR;
}

JNIEXPORT void JNICALL JNI(release)(JNIEnv *env, jobject self, jlong handle) {
    destroy((Fish *)(intptr_t)handle);
}
