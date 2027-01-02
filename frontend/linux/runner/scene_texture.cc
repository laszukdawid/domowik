// Original native GPU texture experiment, ADR 0010 / issue 0078.
#include "scene_texture.h"
#include <epoxy/gl.h>
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <vector>

namespace {
using Clock = std::chrono::steady_clock;
struct Mesh {
  // CPU payload is immutable after publication. Only GL handles change on the
  // render thread, so shared snapshots can compare payloads without its lock.
  std::vector<float> vertices; GLuint buffer=0;
  std::vector<float> coordinates; std::vector<uint8_t> rgba;
  std::vector<uint8_t> materials;
  int width=1,height=1,layers=1; GLuint uv_buffer=0,image=0;
  Mesh(std::vector<float> v={},GLuint b=0):vertices(std::move(v)),buffer(b){}
};
struct Group { std::string mesh; bool transparent=false; std::vector<float> instances; GLuint vao=0,buffer=0; };
struct Renderer {
  std::mutex mutex;
  std::mutex camera_mutex;
  std::map<std::string,std::shared_ptr<Mesh>> meshes;
  uint64_t mesh_revision=0;
  std::vector<Group> groups;
  std::array<float,16> camera{};
  GLuint program=0,texture=0,framebuffer=0,depth=0;
  int width=800,height=600,allocated_width=0,allocated_height=0;
  int requested_width=800,requested_height=600;
  bool scene_dirty=true;
  uint64_t frames=0,mesh_uploads=0,instance_uploads=0;
  std::atomic<uint64_t> camera_updates{0};
  uint64_t scene_updates=0,triangles=0,draw_calls=0;
  double render_us=0;
  std::string driver,error;
  GdkGLContext* context=nullptr; // identity only, not an owning context reference
  bool diagnostic_readback=false;
  uint64_t diagnostic_pixels=0;
  uint64_t orientation_top_red=0,orientation_bottom_blue=0;
};
std::mutex retired_mutex;
std::vector<Renderer*> retired;

void clear_gpu(Renderer* r) {
  for(auto& [_,mesh]:r->meshes) {auto& m=*mesh;if(m.buffer)glDeleteBuffers(1,&m.buffer);if(m.uv_buffer)glDeleteBuffers(1,&m.uv_buffer);if(m.image)glDeleteTextures(1,&m.image);m.buffer=m.uv_buffer=m.image=0;}
  for(auto& g:r->groups) {if(g.buffer)glDeleteBuffers(1,&g.buffer);if(g.vao)glDeleteVertexArrays(1,&g.vao);g.buffer=g.vao=0;}
  if(r->program)glDeleteProgram(r->program);
  if(r->texture)glDeleteTextures(1,&r->texture);
  if(r->framebuffer)glDeleteFramebuffers(1,&r->framebuffer);
  if(r->depth)glDeleteRenderbuffers(1,&r->depth);
  r->program=r->texture=r->framebuffer=r->depth=0;r->allocated_width=0;
}

GLuint shader(GLenum kind,const std::string& text,std::string& error) {
  GLuint shader=glCreateShader(kind);const char* source=text.c_str();glShaderSource(shader,1,&source,nullptr);glCompileShader(shader);
  GLint good=0;glGetShaderiv(shader,GL_COMPILE_STATUS,&good);
  if(!good){char log[4096];GLsizei length=0;glGetShaderInfoLog(shader,sizeof(log),&length,log);error.assign(log,length);glDeleteShader(shader);return 0;}
  return shader;
}

// Derives camera world position (perspective: w=1) or unit world view
// direction toward the viewer (orthographic: w=0) from a column-major clip
// matrix, matching frontend/renderer/src/lib.rs camera_world_pos.
std::array<float,4> camera_world_pos(const std::array<float,16>& camera) {
  double a[4][5]{};
  for(int r=0;r<4;++r){
    for(int c=0;c<4;++c)a[r][c]=static_cast<double>(camera[c*4+r]);
    a[r][4]=(r==2)?1.0:0.0;
  }
  for(int col=0;col<4;++col){
    int pivot=col;double best=std::abs(a[col][col]);
    for(int r=col+1;r<4;++r){const double v=std::abs(a[r][col]);if(v>best){best=v;pivot=r;}}
    if(!std::isfinite(best)||best<=1e-18)return {0.f,0.f,1.f,0.f};
    if(pivot!=col){for(int c=col;c<5;++c)std::swap(a[col][c],a[pivot][c]);}
    const double diag=a[col][col];
    for(int r=col+1;r<4;++r){
      const double factor=a[r][col]/diag;a[r][col]=0.0;
      for(int c=col+1;c<5;++c)a[r][c]-=factor*a[col][c];
    }
  }
  double x[4]{};
  for(int r=3;r>=0;--r){
    double sum=a[r][4];
    for(int c=r+1;c<4;++c)sum-=a[r][c]*x[c];
    x[r]=sum/a[r][r];
    if(!std::isfinite(x[r]))return {0.f,0.f,1.f,0.f};
  }
  const double max_xyz=std::max({std::abs(x[0]),std::abs(x[1]),std::abs(x[2])});
  if(std::abs(x[3])>1e-6*std::max(max_xyz,1.0)){
    const float px=static_cast<float>(x[0]/x[3]);
    const float py=static_cast<float>(x[1]/x[3]);
    const float pz=static_cast<float>(x[2]/x[3]);
    if(std::isfinite(px)&&std::isfinite(py)&&std::isfinite(pz))return {px,py,pz,1.f};
  } else {
    const double dx=-x[0],dy=-x[1],dz=-x[2];
    const double len=std::sqrt(dx*dx+dy*dy+dz*dz);
    if(std::isfinite(len)&&len>1e-12){
      return {static_cast<float>(dx/len),static_cast<float>(dy/len),static_cast<float>(dz/len),0.f};
    }
  }
  return {0.f,0.f,1.f,0.f};
}

bool initialize(Renderer* r) {
  const std::string prelude=epoxy_is_desktop_gl()?"#version 150\n":"#version 300 es\nprecision highp float;\n";
  GLuint vertex=shader(GL_VERTEX_SHADER,prelude+R"(
in vec3 aPosition; in vec3 aNormal; in vec4 aColor;
in vec3 aUvLayer; in vec2 aWrap;
in vec4 aMatPbr; in vec4 aMatEmissive;
out vec2 vUv; flat out int vLayer; flat out vec2 vWrap;
out vec2 vMatPbr; out vec3 vMatEmissive; flat out int vMatFlags;
in vec4 iM0; in vec4 iM1; in vec4 iM2; in vec4 iM3;
in vec3 iN0; in vec3 iN1; in vec3 iN2; in vec4 iColor;
uniform mat4 uCamera; out vec3 vNormal; out vec4 vColor; out vec3 vWorldPos;
// OpenGL framebuffer rows are bottom-origin; Flutter samples this external
// texture with top-origin presentation. Reflect clip Y, not world/camera data.
void main(){mat4 m=mat4(iM0,iM1,iM2,iM3);vec4 world=m*vec4(aPosition,1.0);
gl_Position=uCamera*world;gl_Position.y=-gl_Position.y;
vNormal=mat3(iN0,iN1,iN2)*aNormal;vColor=aColor*iColor;
vUv=aUvLayer.xy;vLayer=int(aUvLayer.z);vWrap=aWrap;vWorldPos=world.xyz;
vMatPbr=aMatPbr.xy;vMatEmissive=aMatEmissive.rgb;vMatFlags=int(floor(aMatPbr.w*255.0+0.5));}
)",r->error);
  GLuint fragment=shader(GL_FRAGMENT_SHADER,prelude+R"(
const float PI=3.14159265;
in vec3 vNormal; in vec4 vColor; in vec3 vWorldPos; out vec4 color;
in vec2 vUv; flat in int vLayer; flat in vec2 vWrap;
in vec2 vMatPbr; in vec3 vMatEmissive; flat in int vMatFlags;
uniform highp sampler2DArray uBaseColor;
uniform vec4 uCameraWorldPos;
vec3 fresnelSchlick(float cosTheta,vec3 f0){
float oneMinus=clamp(1.0-cosTheta,0.0,1.0);
float m2=oneMinus*oneMinus;
float m5=m2*m2*oneMinus;
return f0+(vec3(1.0)-f0)*m5;
}
vec3 fresnelSchlickRoughness(float cosTheta,vec3 f0,float roughness){
float oneMinus=clamp(1.0-cosTheta,0.0,1.0);
float m2=oneMinus*oneMinus;
float m5=m2*m2*oneMinus;
vec3 fMax=max(vec3(1.0-roughness),f0);
return f0+(fMax-f0)*m5;
}
vec3 evalDirectGgx(vec3 n,vec3 v,vec3 l,vec3 radiance,vec3 albedo,vec3 f0,float metallic,float a2,float ndotv){
float ndotl=max(dot(n,l),0.0);
vec3 hRaw=v+l;
float hLen=length(hRaw);
if(ndotl<=0.0||hLen<=1e-6)return vec3(0.0);
vec3 h=hRaw/hLen;
float ndoth=max(dot(n,h),0.0);
float vdoth=max(dot(v,h),0.0);
float denomD=ndoth*ndoth*(a2-1.0)+1.0;
float ndf=a2/(PI*denomD*denomD);
float visV=ndotl*sqrt(ndotv*ndotv*(1.0-a2)+a2);
float visL=ndotv*sqrt(ndotl*ndotl*(1.0-a2)+a2);
float vis=0.5/max(visV+visL,1e-6);
vec3 f=fresnelSchlick(vdoth,f0);
vec3 kd=(vec3(1.0)-f)*(1.0-metallic);
vec3 diffuse=kd*albedo*(1.0/PI);
vec3 specular=f*(ndf*vis);
return (diffuse+specular)*radiance*ndotl;
}
vec3 envSpecularRadiance(vec3 r,vec3 n,float roughness,vec3 keyDir,vec3 fillDir){
vec3 mixed=mix(r,n,roughness*roughness*0.65);
float mLen=length(mixed);
vec3 dir=mLen>1e-6?(mixed/mLen):n;
float up=clamp(dir.y,-1.0,1.0);
float sharpT=smoothstep(-0.35-0.55*roughness,0.45+0.45*roughness,up);
vec3 ground=vec3(0.28,0.25,0.21);
vec3 sky=vec3(0.54,0.60,0.69);
vec3 env=mix(ground,sky,sharpT);
float horizonBand=exp(-abs(up)*mix(5.5,1.4,roughness))*(1.0-0.55*roughness);
env+=vec3(0.26,0.24,0.21)*horizonBand;
float kd=dot(dir,keyDir);
if(kd>0.0)env+=vec3(0.42,0.40,0.36)*pow(kd,mix(18.0,2.0,roughness))*(1.0-0.65*roughness);
float fd=dot(dir,fillDir);
if(fd>0.0)env+=vec3(0.18,0.20,0.24)*pow(fd,mix(10.0,2.0,roughness))*(1.0-0.65*roughness);
return env;
}
void main(){vec2 uv=vUv;vec2 halfTexel=0.5/vec2(textureSize(uBaseColor,0).xy);
for(int i=0;i<2;i++){if(vWrap[i]==1.0)uv[i]=clamp(uv[i],halfTexel[i],1.0-halfTexel[i]);if(vWrap[i]==2.0)uv[i]=clamp(1.0-abs(mod(uv[i],2.0)-1.0),halfTexel[i],1.0-halfTexel[i]);}
vec4 texel=texture(uBaseColor,vec3(uv,float(max(vLayer,0))));vec4 base=vColor;
// Decode display colours once; sRGB texture sampling already returns linear RGB.
vec3 linear=mix(pow((base.rgb+0.055)/1.055,vec3(2.4)),base.rgb/12.92,lessThanEqual(base.rgb,vec3(0.04045)));
if(vLayer>=0){linear*=texel.rgb;base.a*=texel.a;}
if(base.a<0.01)discard;
float nLen=length(vNormal);
vec3 n=nLen>1e-6?(vNormal/nLen):vec3(0.0,1.0,0.0);
if(!gl_FrontFacing)n=-n;
// Procedural floor finish shading on upward floor slab surfaces (vLayer == -2),
// matching scene.wgsl across WebGPU/Metal and Linux OpenGL.
if(vLayer==-2&&n.y>0.95){
vec2 p=vWorldPos.xz;
float warmth=base.r-base.b;
if(warmth>0.10){
float plankW=0.18;float plankL=1.20;
float row=floor(p.y/plankW);
float rowHash=fract(sin(row*127.1)*43758.5453);
float px=p.x+rowHash*plankL;
float col=floor(px/plankL);
float plankH=fract(sin(row*127.1+col*311.7)*43758.5453);
float grain=sin(p.y*95.0+sin(p.x*3.5+plankH*6.2831853)*1.6)*0.018;
float uRow=fract(p.y/plankW);
float edgeRow=min(uRow,1.0-uRow);
float seamRow=1.0-smoothstep(0.0,0.032,edgeRow);
float uCol=fract(px/plankL);
float edgeCol=min(uCol,1.0-uCol);
float seamCol=1.0-smoothstep(0.0,0.0055,edgeCol);
float seam=max(seamRow,seamCol*0.75);
float plankFactor=(1.0+(plankH-0.5)*0.09+grain)*(1.0-0.11*seam);
linear*=plankFactor;
}else{
float tilePitch=0.45;
vec2 ti=floor(p/tilePitch);
vec2 tu=fract(p/tilePitch);
float edge=min(min(tu.x,1.0-tu.x),min(tu.y,1.0-tu.y));
float grout=1.0-smoothstep(0.0,0.016,edge);
float tileH=fract(sin(dot(ti,vec2(127.1,311.7)))*43758.5453);
float tileFactor=(1.0+(tileH-0.5)*0.045)*(1.0-0.13*grout);
linear*=tileFactor;
}}
// Crisp foamcore architectural cut-cap brightening on horizontal wall tops (vLayer == -3).
if(vLayer==-3&&n.y>0.95){
linear=mix(linear,vec3(0.96,0.95,0.93),0.24)*1.08;
}
// Shared architectural lighting rig in linear RGB (+Y up), matching scene.wgsl.
vec3 keyDir=normalize(vec3(0.58,0.72,0.38));
vec3 fillDir=normalize(vec3(-0.32,0.34,-0.88));
float hemiT=n.y*0.5+0.5;
vec3 hemi=mix(vec3(0.24,0.21,0.18),vec3(0.37,0.41,0.47),hemiT);
float groundProx=1.0-smoothstep(0.0,0.55,abs(vWorldPos.y));
float groundAo=1.0-0.14*groundProx*(1.0-max(n.y,0.0));
if((vMatFlags&1)!=0){
float metallic=clamp(vMatPbr.x,0.0,1.0);
float roughness=clamp(vMatPbr.y,0.04,1.0);
float alpha=roughness*roughness;
float a2=alpha*alpha;
vec3 f0=mix(vec3(0.04),linear,metallic);
vec3 viewVec=uCameraWorldPos.w>0.5?(uCameraWorldPos.xyz-vWorldPos):uCameraWorldPos.xyz;
float vLen=length(viewVec);
vec3 v=vLen>1e-6?(viewVec/vLen):vec3(0.0,0.0,1.0);
float ndotv=max(dot(n,v),1e-4);
vec3 keyRadiance=vec3(1.0,0.95,0.86)*(0.68*PI);
vec3 fillRadiance=vec3(0.84,0.91,1.0)*(0.18*PI);
vec3 directKey=evalDirectGgx(n,v,keyDir,keyRadiance,linear,f0,metallic,a2,ndotv);
vec3 directFill=evalDirectGgx(n,v,fillDir,fillRadiance,linear,f0,metallic,a2,ndotv);
vec3 fEnv=fresnelSchlickRoughness(ndotv,f0,roughness);
vec3 kdEnv=(vec3(1.0)-fEnv)*(1.0-metallic);
vec3 ambientDiff=kdEnv*linear*hemi;
vec3 refl=reflect(-v,n);
vec3 envSpec=envSpecularRadiance(refl,n,roughness,keyDir,fillDir);
vec3 ambientSpec=fEnv*envSpec*mix(1.0,0.72,roughness*roughness);
vec3 lit=directKey+directFill+(ambientDiff+ambientSpec)*groundAo+vMatEmissive;
linear=clamp(lit,vec3(0.0),vec3(1.0));
}else{
vec3 key=vec3(1.0,0.95,0.86)*(0.68*max(dot(n,keyDir),0.0));
vec3 fill=vec3(0.84,0.91,1.0)*(0.18*max(dot(n,fillDir),0.0));
linear=clamp(linear*((hemi+key+fill)*groundAo),vec3(0.0),vec3(1.0));
}
color=vec4(mix(1.055*pow(linear,vec3(1.0/2.4))-0.055,linear*12.92,lessThanEqual(linear,vec3(0.0031308))),base.a);}
)",r->error);
  if(!vertex||!fragment){if(vertex)glDeleteShader(vertex);if(fragment)glDeleteShader(fragment);return false;}
  r->program=glCreateProgram();glAttachShader(r->program,vertex);glAttachShader(r->program,fragment);
  const char* attrs[]={"aPosition","aNormal","aColor","iM0","iM1","iM2","iM3","iN0","iN1","iN2","iColor","aUvLayer","aWrap","aMatPbr","aMatEmissive"};
  for(GLuint i=0;i<15;i++)glBindAttribLocation(r->program,i,attrs[i]);
  glLinkProgram(r->program);glDeleteShader(vertex);glDeleteShader(fragment);
  GLint good=0;glGetProgramiv(r->program,GL_LINK_STATUS,&good);
  if(!good){char log[4096];GLsizei length=0;glGetProgramInfoLog(r->program,sizeof(log),&length,log);r->error.assign(log,length);glDeleteProgram(r->program);r->program=0;return false;}
  const auto* driver=glGetString(GL_RENDERER);r->driver=driver?reinterpret_cast<const char*>(driver):"unknown";
  return true;
}

void upload(Renderer* r) {
  glActiveTexture(GL_TEXTURE0);
  glBindBuffer(GL_PIXEL_UNPACK_BUFFER,0);glPixelStorei(GL_UNPACK_ALIGNMENT,1);glPixelStorei(GL_UNPACK_ROW_LENGTH,0);glPixelStorei(GL_UNPACK_IMAGE_HEIGHT,0);glPixelStorei(GL_UNPACK_SKIP_PIXELS,0);glPixelStorei(GL_UNPACK_SKIP_ROWS,0);glPixelStorei(GL_UNPACK_SKIP_IMAGES,0);
  for(auto& [key,mesh]:r->meshes) {auto& m=*mesh;if(m.buffer==0){glGenBuffers(1,&m.buffer);glBindBuffer(GL_ARRAY_BUFFER,m.buffer);glBufferData(GL_ARRAY_BUFFER,m.vertices.size()*sizeof(float),m.vertices.data(),GL_STATIC_DRAW);r->mesh_uploads++;
    const size_t vertex_count=m.vertices.size()/10;
    const float surface_layer=key.rfind("geometry:floor:",0)==0?-2.f:(key=="builtin:wall"||key.rfind("geometry:join:",0)==0?-3.f:-1.f);
    const uint8_t default_mat[8]={0,217,0,0,0,0,0,0};
    std::vector<uint8_t> aux(vertex_count*28);
    for(size_t i=0;i<vertex_count;++i){
      float coord[5];
      if(!m.coordinates.empty()){std::copy_n(&m.coordinates[i*5],5,coord);}
      else{coord[0]=0.f;coord[1]=0.f;coord[2]=surface_layer;coord[3]=0.f;coord[4]=0.f;}
      std::memcpy(&aux[i*28],coord,20);
      const uint8_t* mat=!m.materials.empty()?&m.materials[i*8]:default_mat;
      std::memcpy(&aux[i*28+20],mat,8);
    }
    glGenBuffers(1,&m.uv_buffer);glBindBuffer(GL_ARRAY_BUFFER,m.uv_buffer);glBufferData(GL_ARRAY_BUFFER,aux.size(),aux.data(),GL_STATIC_DRAW);
    const uint8_t white[]={255,255,255,255};glGenTextures(1,&m.image);glBindTexture(GL_TEXTURE_2D_ARRAY,m.image);glTexParameteri(GL_TEXTURE_2D_ARRAY,GL_TEXTURE_MIN_FILTER,GL_LINEAR);glTexParameteri(GL_TEXTURE_2D_ARRAY,GL_TEXTURE_MAG_FILTER,GL_LINEAR);glTexParameteri(GL_TEXTURE_2D_ARRAY,GL_TEXTURE_WRAP_S,GL_REPEAT);glTexParameteri(GL_TEXTURE_2D_ARRAY,GL_TEXTURE_WRAP_T,GL_REPEAT);glTexImage3D(GL_TEXTURE_2D_ARRAY,0,GL_SRGB8_ALPHA8,m.width,m.height,m.layers,0,GL_RGBA,GL_UNSIGNED_BYTE,m.rgba.empty()?white:m.rgba.data());
  }}
  if(!r->scene_dirty)return;
  for(auto& g:r->groups) {
    if(g.vao)glDeleteVertexArrays(1,&g.vao);if(g.buffer)glDeleteBuffers(1,&g.buffer);g.vao=g.buffer=0;
    glGenVertexArrays(1,&g.vao);glBindVertexArray(g.vao);
    auto mesh=r->meshes.find(g.mesh);if(mesh==r->meshes.end())continue;
    glBindBuffer(GL_ARRAY_BUFFER,mesh->second->buffer);
    for(GLuint i=0;i<3;i++){glEnableVertexAttribArray(i);glVertexAttribPointer(i,i==2?4:3,GL_FLOAT,GL_FALSE,10*sizeof(float),reinterpret_cast<void*>((i==0?0:i==1?3:6)*sizeof(float)));}
    glBindBuffer(GL_ARRAY_BUFFER,mesh->second->uv_buffer);
    glEnableVertexAttribArray(11);glVertexAttribPointer(11,3,GL_FLOAT,GL_FALSE,28,nullptr);
    glEnableVertexAttribArray(12);glVertexAttribPointer(12,2,GL_FLOAT,GL_FALSE,28,reinterpret_cast<void*>(12));
    glEnableVertexAttribArray(13);glVertexAttribPointer(13,4,GL_UNSIGNED_BYTE,GL_TRUE,28,reinterpret_cast<void*>(20));
    glEnableVertexAttribArray(14);glVertexAttribPointer(14,4,GL_UNSIGNED_BYTE,GL_TRUE,28,reinterpret_cast<void*>(24));
    glGenBuffers(1,&g.buffer);glBindBuffer(GL_ARRAY_BUFFER,g.buffer);glBufferData(GL_ARRAY_BUFFER,g.instances.size()*sizeof(float),g.instances.data(),GL_STATIC_DRAW);
    for(GLuint i=3;i<11;i++){const int offset=i<7?(i-3)*4:i<10?16+(i-7)*3:25;glEnableVertexAttribArray(i);glVertexAttribPointer(i,i<7||i==10?4:3,GL_FLOAT,GL_FALSE,29*sizeof(float),reinterpret_cast<void*>(offset*sizeof(float)));glVertexAttribDivisor(i,1);}
    r->instance_uploads++;
  }
  r->scene_dirty=false;
}

struct GlState {
  GLint fbo=0,read_fbo=0,program=0,vao=0,buffer=0,renderbuffer=0,viewport[4]{},active=0,texture=0,depth_func=0,blend_src=0,blend_dst=0,blend_src_alpha=0,blend_dst_alpha=0;
  GLboolean depth_test,blend,scissor,cull,stencil,depth_mask,color_mask[4]{};
  GLfloat clear_color[4]{},clear_depth=1.f,depth_range[2]{0.f,1.f};
  GlState(){glGetIntegerv(GL_FRAMEBUFFER_BINDING,&fbo);glGetIntegerv(GL_READ_FRAMEBUFFER_BINDING,&read_fbo);glGetIntegerv(GL_CURRENT_PROGRAM,&program);glGetIntegerv(GL_VERTEX_ARRAY_BINDING,&vao);glGetIntegerv(GL_ARRAY_BUFFER_BINDING,&buffer);glGetIntegerv(GL_RENDERBUFFER_BINDING,&renderbuffer);glGetIntegerv(GL_VIEWPORT,viewport);glGetIntegerv(GL_ACTIVE_TEXTURE,&active);glGetIntegerv(GL_TEXTURE_BINDING_2D,&texture);glGetIntegerv(GL_DEPTH_FUNC,&depth_func);glGetIntegerv(GL_BLEND_SRC_RGB,&blend_src);glGetIntegerv(GL_BLEND_DST_RGB,&blend_dst);glGetIntegerv(GL_BLEND_SRC_ALPHA,&blend_src_alpha);glGetIntegerv(GL_BLEND_DST_ALPHA,&blend_dst_alpha);glGetBooleanv(GL_DEPTH_WRITEMASK,&depth_mask);glGetBooleanv(GL_COLOR_WRITEMASK,color_mask);glGetFloatv(GL_COLOR_CLEAR_VALUE,clear_color);glGetFloatv(GL_DEPTH_CLEAR_VALUE,&clear_depth);glGetFloatv(GL_DEPTH_RANGE,depth_range);depth_test=glIsEnabled(GL_DEPTH_TEST);blend=glIsEnabled(GL_BLEND);scissor=glIsEnabled(GL_SCISSOR_TEST);cull=glIsEnabled(GL_CULL_FACE);stencil=glIsEnabled(GL_STENCIL_TEST);}
  ~GlState(){glBindFramebuffer(GL_DRAW_FRAMEBUFFER,fbo);glBindFramebuffer(GL_READ_FRAMEBUFFER,read_fbo);glUseProgram(program);glBindVertexArray(vao);glBindBuffer(GL_ARRAY_BUFFER,buffer);glBindRenderbuffer(GL_RENDERBUFFER,renderbuffer);glViewport(viewport[0],viewport[1],viewport[2],viewport[3]);glActiveTexture(active);glBindTexture(GL_TEXTURE_2D,texture);glDepthFunc(depth_func);glDepthMask(depth_mask);glClearDepthf(clear_depth);glDepthRangef(depth_range[0],depth_range[1]);glColorMask(color_mask[0],color_mask[1],color_mask[2],color_mask[3]);glBlendFuncSeparate(blend_src,blend_dst,blend_src_alpha,blend_dst_alpha);glClearColor(clear_color[0],clear_color[1],clear_color[2],clear_color[3]);for(auto p:{std::pair<GLenum,GLboolean>{GL_DEPTH_TEST,depth_test},{GL_BLEND,blend},{GL_SCISSOR_TEST,scissor},{GL_CULL_FACE,cull},{GL_STENCIL_TEST,stencil}}){if(p.second)glEnable(p.first);else glDisable(p.first);}}
};
struct FrontFaceState {
  GLint previous=GL_CCW;
  // Clip-Y reflection reverses projected winding. Keep gl_FrontFacing aligned
  // with the unchanged world-space normals used for two-sided lighting.
  FrontFaceState(){glGetIntegerv(GL_FRONT_FACE,&previous);glFrontFace(GL_CW);}
  ~FrontFaceState(){glFrontFace(previous);}
};
// Flutter shares this GL context. Preserve the unit-0 array binding and every
// pixel-unpack setting touched by model uploads, including any host PBO.
struct TextureState {
  GLint active=0,array=0,buffer=0,sampler=0,values[6]{};
  const bool sampler_objects=!epoxy_is_desktop_gl()||epoxy_gl_version()>=33||epoxy_has_gl_extension("GL_ARB_sampler_objects");
  const GLenum names[6]={GL_UNPACK_ALIGNMENT,GL_UNPACK_ROW_LENGTH,GL_UNPACK_IMAGE_HEIGHT,GL_UNPACK_SKIP_PIXELS,GL_UNPACK_SKIP_ROWS,GL_UNPACK_SKIP_IMAGES};
  TextureState(){glGetIntegerv(GL_ACTIVE_TEXTURE,&active);glActiveTexture(GL_TEXTURE0);glGetIntegerv(GL_TEXTURE_BINDING_2D_ARRAY,&array);if(sampler_objects){glGetIntegerv(GL_SAMPLER_BINDING,&sampler);glBindSampler(0,0);}glGetIntegerv(GL_PIXEL_UNPACK_BUFFER_BINDING,&buffer);for(int i=0;i<6;i++)glGetIntegerv(names[i],&values[i]);glActiveTexture(active);}
  ~TextureState(){glActiveTexture(GL_TEXTURE0);glBindTexture(GL_TEXTURE_2D_ARRAY,array);if(sampler_objects)glBindSampler(0,sampler);glBindBuffer(GL_PIXEL_UNPACK_BUFFER,buffer);for(int i=0;i<6;i++)glPixelStorei(names[i],values[i]);glActiveTexture(active);}
};
}

typedef struct _DomowikSceneTexture {FlTextureGL parent;Renderer* renderer;} DomowikSceneTexture;
typedef struct _DomowikSceneTextureClass {FlTextureGLClass parent;} DomowikSceneTextureClass;
G_DEFINE_TYPE(DomowikSceneTexture,domowik_scene_texture,fl_texture_gl_get_type())

static gboolean populate(FlTextureGL* base,uint32_t* target,uint32_t* name,uint32_t* width,uint32_t* height,GError** error) {
  auto* r=reinterpret_cast<DomowikSceneTexture*>(base)->renderer;
  std::lock_guard<std::mutex> lock(r->mutex);GlState restore;FrontFaceState front_face;TextureState texture_state;
  std::array<float,16> camera;
  {std::lock_guard<std::mutex> camera_lock(r->camera_mutex);camera=r->camera;r->width=r->requested_width;r->height=r->requested_height;}
  GdkGLContext* current=gdk_gl_context_get_current();
  {std::lock_guard<std::mutex> retired_lock(retired_mutex);for(auto* old:retired){if(old->context==current)clear_gpu(old);delete old;}retired.clear();}
  if(r->context!=current){r->context=current;r->program=r->texture=r->framebuffer=r->depth=0;r->allocated_width=0;for(auto& [_,m]:r->meshes)m->buffer=m->uv_buffer=m->image=0;for(auto& g:r->groups)g.vao=g.buffer=0;r->scene_dirty=true;}
  const auto start=Clock::now();
  if(!r->program&&!initialize(r)){g_set_error_literal(error,g_quark_from_static_string("domowik-3d"),1,r->error.c_str());return FALSE;}
  if(r->allocated_width!=r->width||r->allocated_height!=r->height){
    if(!r->texture)glGenTextures(1,&r->texture);glBindTexture(GL_TEXTURE_2D,r->texture);glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_MIN_FILTER,GL_LINEAR);glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_MAG_FILTER,GL_LINEAR);glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_WRAP_S,GL_CLAMP_TO_EDGE);glTexParameteri(GL_TEXTURE_2D,GL_TEXTURE_WRAP_T,GL_CLAMP_TO_EDGE);glTexImage2D(GL_TEXTURE_2D,0,GL_RGBA8,r->width,r->height,0,GL_RGBA,GL_UNSIGNED_BYTE,nullptr);
    if(!r->framebuffer)glGenFramebuffers(1,&r->framebuffer);glBindFramebuffer(GL_FRAMEBUFFER,r->framebuffer);glFramebufferTexture2D(GL_FRAMEBUFFER,GL_COLOR_ATTACHMENT0,GL_TEXTURE_2D,r->texture,0);
    if(!r->depth)glGenRenderbuffers(1,&r->depth);glBindRenderbuffer(GL_RENDERBUFFER,r->depth);glRenderbufferStorage(GL_RENDERBUFFER,GL_DEPTH_COMPONENT24,r->width,r->height);glFramebufferRenderbuffer(GL_FRAMEBUFFER,GL_DEPTH_ATTACHMENT,GL_RENDERBUFFER,r->depth);
    if(glCheckFramebufferStatus(GL_FRAMEBUFFER)!=GL_FRAMEBUFFER_COMPLETE){r->error="Incomplete 3D framebuffer";g_set_error_literal(error,g_quark_from_static_string("domowik-3d"),2,r->error.c_str());return FALSE;}
    r->allocated_width=r->width;r->allocated_height=r->height;
  }
  glBindFramebuffer(GL_FRAMEBUFFER,r->framebuffer);glViewport(0,0,r->width,r->height);glDisable(GL_SCISSOR_TEST);glDisable(GL_STENCIL_TEST);glColorMask(GL_TRUE,GL_TRUE,GL_TRUE,GL_TRUE);glDisable(GL_CULL_FACE);glEnable(GL_DEPTH_TEST);glDepthFunc(GL_LEQUAL);glDepthMask(GL_TRUE);glClearDepthf(1.f);glDepthRangef(0.f,1.f);glDisable(GL_BLEND);glClearColor(234.f/255.f,229.f/255.f,220.f/255.f,1.f);glClear(GL_COLOR_BUFFER_BIT|GL_DEPTH_BUFFER_BIT);
  const auto cam_pos=camera_world_pos(camera);
  upload(r);glUseProgram(r->program);glUniformMatrix4fv(glGetUniformLocation(r->program,"uCamera"),1,GL_FALSE,camera.data());glUniform4fv(glGetUniformLocation(r->program,"uCameraWorldPos"),1,cam_pos.data());glUniform1i(glGetUniformLocation(r->program,"uBaseColor"),0);
  r->draw_calls=0;r->triangles=0;
  for(bool transparent:{false,true}) {
    if(transparent){glEnable(GL_BLEND);glBlendFuncSeparate(GL_SRC_ALPHA,GL_ONE_MINUS_SRC_ALPHA,GL_ONE,GL_ONE_MINUS_SRC_ALPHA);glDepthMask(GL_FALSE);}
    for(auto& g:r->groups){if(g.transparent!=transparent)continue;auto m=r->meshes.find(g.mesh);if(m==r->meshes.end()||!g.vao)continue;
      glBindTexture(GL_TEXTURE_2D_ARRAY,m->second->image);glBindVertexArray(g.vao);glDrawArraysInstanced(GL_TRIANGLES,0,m->second->vertices.size()/10,g.instances.size()/29);r->draw_calls++;r->triangles+=m->second->vertices.size()/30*(g.instances.size()/29);
    }
  }
  // Readback exists only for an explicit diagnostic probe, never normal frames.
  if(r->diagnostic_readback){std::vector<uint8_t> pixels(r->width*r->height*4);glReadPixels(0,0,r->width,r->height,GL_RGBA,GL_UNSIGNED_BYTE,pixels.data());r->diagnostic_pixels=0;r->orientation_top_red=0;r->orientation_bottom_blue=0;for(size_t i=0;i<pixels.size();i+=4){if(std::abs(int(pixels[i])-234)+std::abs(int(pixels[i+1])-229)+std::abs(int(pixels[i+2])-220)>20)r->diagnostic_pixels++;const size_t row=i/4/r->width;const bool red=pixels[i]>80&&pixels[i]>2*pixels[i+2]&&pixels[i]>2*pixels[i+1];const bool blue=pixels[i+2]>80&&pixels[i+2]>2*pixels[i]&&pixels[i+2]>2*pixels[i+1];if(row<static_cast<size_t>(r->height/2)&&red)r->orientation_top_red++;if(row>=static_cast<size_t>(r->height/2)&&blue)r->orientation_bottom_blue++;}r->diagnostic_readback=false;}
  r->frames++;r->render_us=std::chrono::duration<double,std::micro>(Clock::now()-start).count();
  *target=GL_TEXTURE_2D;*name=r->texture;*width=r->width;*height=r->height;return TRUE;
}

static void dispose_texture(GObject* object){auto* texture=reinterpret_cast<DomowikSceneTexture*>(object);if(texture->renderer){std::lock_guard<std::mutex> lock(retired_mutex);retired.push_back(texture->renderer);texture->renderer=nullptr;}G_OBJECT_CLASS(domowik_scene_texture_parent_class)->dispose(object);}
static void domowik_scene_texture_class_init(DomowikSceneTextureClass* klass){FL_TEXTURE_GL_CLASS(klass)->populate=populate;G_OBJECT_CLASS(klass)->dispose=dispose_texture;}
static void domowik_scene_texture_init(DomowikSceneTexture* texture){texture->renderer=new Renderer();}

namespace {
struct Channel {FlTextureRegistrar* registrar;DomowikSceneTexture* texture=nullptr;uint64_t session=0;};
std::atomic<uint64_t> next_session{1};
FlValue* field(FlValue* value,const char* name){return value&&fl_value_get_type(value)==FL_VALUE_TYPE_MAP?fl_value_lookup_string(value,name):nullptr;}
bool floats(FlValue* value,size_t expected,std::vector<float>& out){
  if(!value)return false;const auto type=fl_value_get_type(value);if(type!=FL_VALUE_TYPE_FLOAT32_LIST&&type!=FL_VALUE_TYPE_FLOAT_LIST)return false;const size_t count=fl_value_get_length(value);
  if(expected&&count!=expected)return false;if(count>10'000'000)return false;
  if(type==FL_VALUE_TYPE_FLOAT32_LIST){const float* p=fl_value_get_float32_list(value);out.assign(p,p+count);}
  else if(type==FL_VALUE_TYPE_FLOAT_LIST){const double* p=fl_value_get_float_list(value);out.assign(p,p+count);}
  else return false;
  return std::all_of(out.begin(),out.end(),[](float v){return std::isfinite(v);});
}
bool decode_mesh(FlValue* args,Mesh& incoming){
  if(!floats(field(args,"vertices"),0,incoming.vertices)||incoming.vertices.size()%30)return false;
  const size_t vertex_count=incoming.vertices.size()/10;
  FlValue* mat=field(args,"materials");
  if(mat&&fl_value_get_type(mat)!=FL_VALUE_TYPE_NULL){
    const size_t expected_mat=vertex_count*8;
    if(fl_value_get_type(mat)!=FL_VALUE_TYPE_UINT8_LIST||expected_mat>64*1024*1024||fl_value_get_length(mat)!=expected_mat)return false;
    const auto* mat_bytes=fl_value_get_uint8_list(mat);
    incoming.materials.assign(mat_bytes,mat_bytes+expected_mat);
  }
  FlValue* t=field(args,"texture");
  if(!t)return true;
  auto dimension=[&](const char* key,int max){FlValue* v=field(t,key);return v&&fl_value_get_type(v)==FL_VALUE_TYPE_INT&&fl_value_get_int(v)>0&&fl_value_get_int(v)<=max?static_cast<int>(fl_value_get_int(v)):0;};
  incoming.width=dimension("width",2048);incoming.height=dimension("height",2048);incoming.layers=dimension("layers",16);
  const uint64_t size=uint64_t(incoming.width)*incoming.height*incoming.layers*4;FlValue* rgba=field(t,"rgba");
  if(!incoming.width||!incoming.height||!incoming.layers||size>64*1024*1024||!rgba||fl_value_get_type(rgba)!=FL_VALUE_TYPE_UINT8_LIST||fl_value_get_length(rgba)!=size||!floats(field(t,"coordinates"),vertex_count*5,incoming.coordinates)||incoming.coordinates.size()!=vertex_count*5)return false;
  for(size_t i=0;i<incoming.coordinates.size();i+=5){const float* uv=&incoming.coordinates[i];if(std::abs(uv[0])>1e6f||std::abs(uv[1])>1e6f||uv[2]<-1||uv[2]>=incoming.layers||std::floor(uv[2])!=uv[2]||uv[3]<0||uv[3]>2||std::floor(uv[3])!=uv[3]||uv[4]<0||uv[4]>2||std::floor(uv[4])!=uv[4])return false;}
  const auto* bytes=fl_value_get_uint8_list(rgba);incoming.rgba.assign(bytes,bytes+size);return true;
}
bool same_mesh(const Mesh& a,const Mesh& b){return a.vertices==b.vertices&&a.coordinates==b.coordinates&&a.rgba==b.rgba&&a.materials==b.materials&&a.width==b.width&&a.height==b.height&&a.layers==b.layers;}
struct MeshSnapshot {
  uint64_t revision;
  std::map<std::string,std::shared_ptr<Mesh>> meshes;
};
MeshSnapshot snapshot_meshes(Renderer* r){
  std::lock_guard<std::mutex> lock(r->mutex);
  return {r->mesh_revision,r->meshes};
}
// Matches frontend/renderer/src/lib.rs transparent_pass_rank so blended
// ghosted floors, contact shadows, and other translucent geometry draw in
// identical order across Linux OpenGL and WebGPU/Metal.
int transparent_pass_rank(const std::string& mesh) {
  if (mesh.rfind("geometry:floor:", 0) == 0) return 0;
  if (mesh == "builtin:contact_shadow") return 1;
  return 2;
}
struct PreparedScene {
  std::map<std::string,std::shared_ptr<Mesh>> meshes;
  std::vector<Group> groups;
  std::vector<float> camera;
  int width=0,height=0;
};
// No renderer access or GPU calls: decoding, validation, allocation and full
// payload comparisons run against an owning snapshot outside the render lock.
bool prepare_scene(FlValue* args,const MeshSnapshot& snapshot,PreparedScene& out,std::string& error){
  auto fail=[&](const char* why){error=why;return false;};
  FlValue* nodes=field(args,"nodes");
  if(!nodes||fl_value_get_type(nodes)!=FL_VALUE_TYPE_LIST||fl_value_get_length(nodes)>20000)return fail("Invalid scene instances");
  FlValue* incoming=field(args,"meshes");
  if(incoming){
    if(fl_value_get_type(incoming)!=FL_VALUE_TYPE_MAP||fl_value_get_length(incoming)>20000)return fail("Invalid scene meshes");
    for(size_t i=0;i<fl_value_get_length(incoming);i++){
      FlValue* key=fl_value_get_map_key(incoming,i);auto mesh=std::make_shared<Mesh>();
      if(fl_value_get_type(key)!=FL_VALUE_TYPE_STRING||!decode_mesh(fl_value_get_map_value(incoming,i),*mesh))return fail("Invalid scene mesh or texture");
      out.meshes.emplace(fl_value_get_string(key),std::move(mesh));
    }
  }
  uint64_t bytes=0,mat_bytes=0;
  for(const auto& [key,m]:snapshot.meshes)if(!out.meshes.count(key)){bytes+=m->rgba.size();mat_bytes+=m->materials.size();}
  for(const auto& [_,m]:out.meshes){bytes+=m->rgba.size();mat_bytes+=m->materials.size();}
  if(bytes>128*1024*1024)return fail("Scene textures exceed 128 MiB");
  if(mat_bytes>64*1024*1024)return fail("Scene materials exceed 64 MiB");
  FlValue* w=field(args,"width");FlValue* h=field(args,"height");
  const bool has_camera=field(args,"matrix")!=nullptr;
  if(incoming&&!has_camera)return fail("Scene meshes require a matching camera");
  if(has_camera){
    if(!floats(field(args,"matrix"),16,out.camera)||!w||!h||fl_value_get_type(w)!=FL_VALUE_TYPE_INT||fl_value_get_type(h)!=FL_VALUE_TYPE_INT)return fail("Invalid scene camera");
    out.width=std::clamp<int64_t>(fl_value_get_int(w),32,4096);out.height=std::clamp<int64_t>(fl_value_get_int(h),32,4096);
  }
  std::vector<std::pair<std::string,bool>> order;
  std::map<std::pair<std::string,bool>,std::vector<float>> grouped;
  for(size_t i=0;i<fl_value_get_length(nodes);i++){
    FlValue* node=fl_value_get_list_value(nodes,i);FlValue* id=field(node,"mesh");FlValue* transparent=field(node,"transparent");std::vector<float> matrix,normal,color;
    if(!id||fl_value_get_type(id)!=FL_VALUE_TYPE_STRING||!floats(field(node,"matrix"),16,matrix)||!floats(field(node,"normalMatrix"),9,normal)||!floats(field(node,"color"),4,color))return fail("Invalid instance transform");
    std::pair<std::string,bool> key{fl_value_get_string(id),transparent&&fl_value_get_type(transparent)==FL_VALUE_TYPE_BOOL&&fl_value_get_bool(transparent)};
    auto [it,inserted]=grouped.emplace(key,std::vector<float>{});
    if(inserted)order.push_back(key);
    auto& group=it->second;group.insert(group.end(),matrix.begin(),matrix.end());group.insert(group.end(),normal.begin(),normal.end());group.insert(group.end(),color.begin(),color.end());
  }
  std::stable_sort(order.begin(),order.end(),[](const auto& a,const auto& b){
    if(a.second!=b.second)return !a.second&&b.second;
    if(!a.second)return false;
    return transparent_pass_rank(a.first)<transparent_pass_rank(b.first);
  });
  for(const auto& key:order){
    if(!out.meshes.count(key.first)&&!snapshot.meshes.count(key.first))return fail("Missing scene mesh");
    out.groups.push_back(Group{key.first,key.second,std::move(grouped[key]),0,0});
  }
  for(auto it=out.meshes.begin();it!=out.meshes.end();){
    auto existing=snapshot.meshes.find(it->first);
    if(existing!=snapshot.meshes.end()&&same_mesh(*existing->second,*it->second))it=out.meshes.erase(it);else ++it;
  }
  return true;
}
// The caller holds the scene mutex; all displaced GPU objects are retired on
// the GL thread. Unchanged mesh buffers remain resident across scene commits.
void install_mesh(Renderer* r,Renderer* old,const std::string& key,std::shared_ptr<Mesh> incoming){
  auto existing=r->meshes.find(key);
  if(existing==r->meshes.end()){r->meshes.emplace(key,std::move(incoming));r->scene_dirty=true;}
  else {old->meshes.emplace(key,std::move(existing->second));existing->second=std::move(incoming);r->scene_dirty=true;}
  r->mesh_revision++;
}
// Installs a prepared scene under the scene mutex. Meshes it no longer
// references (superseded colour variants, removed models) are retired first,
// so trying colours cannot fill the texture budget; the view uploads a model
// again when a later scene needs it. Instance-only scenes list every node.
void commit_scene(Renderer* r,Renderer* old,PreparedScene& packet){
  old->context=r->context;old->groups=std::move(r->groups);
  std::set<std::string> used;for(const auto& g:packet.groups)used.insert(g.mesh);
  for(auto it=r->meshes.begin();it!=r->meshes.end();){
    if(used.count(it->first)){++it;continue;}
    old->meshes.emplace(it->first,std::move(it->second));it=r->meshes.erase(it);r->mesh_revision++;
  }
  for(auto& [key,m]:packet.meshes)install_mesh(r,old,key,std::move(m));
  r->groups=std::move(packet.groups);
  if(!packet.camera.empty()){std::lock_guard<std::mutex> camera_lock(r->camera_mutex);std::copy(packet.camera.begin(),packet.camera.end(),r->camera.begin());r->requested_width=packet.width;r->requested_height=packet.height;r->camera_updates++;}
  r->scene_dirty=true;r->scene_updates++;
}
void retire(Renderer* old){if(old->meshes.empty()&&old->groups.empty()){delete old;return;}std::lock_guard<std::mutex> lock(retired_mutex);retired.push_back(old);}
void success(FlMethodCall* call,FlValue* value=nullptr){fl_method_call_respond_success(call,value,nullptr);}
void reject(FlMethodCall* call,const char* message){fl_method_call_respond_error(call,"3d-renderer",message,nullptr,nullptr);}
void notify(Channel* c){fl_texture_registrar_mark_texture_frame_available(c->registrar,FL_TEXTURE(c->texture));}
void method(FlMethodChannel*,FlMethodCall* call,gpointer data){
  auto* c=static_cast<Channel*>(data);const char* name=fl_method_call_get_name(call);FlValue* args=fl_method_call_get_args(call);
  if(g_strcmp0(name,"create")==0){
    if(!c->texture){c->texture=reinterpret_cast<DomowikSceneTexture*>(g_object_new(domowik_scene_texture_get_type(),nullptr));c->session=next_session.fetch_add(1);if(!fl_texture_registrar_register_texture(c->registrar,FL_TEXTURE(c->texture))){g_clear_object(&c->texture);reject(call,"Could not register GPU texture");return;}}
    g_autoptr(FlValue) result=fl_value_new_map();fl_value_set_string_take(result,"textureId",fl_value_new_int(fl_texture_get_id(FL_TEXTURE(c->texture))));fl_value_set_string_take(result,"session",fl_value_new_int(c->session));success(call,result);return;
  }
  FlValue* session=field(args,"session");if(!c->texture||!session||fl_value_get_type(session)!=FL_VALUE_TYPE_INT||static_cast<uint64_t>(fl_value_get_int(session))!=c->session){reject(call,"3D surface is closed or stale");return;}
  if(g_strcmp0(name,"destroy")==0){fl_texture_registrar_unregister_texture(c->registrar,FL_TEXTURE(c->texture));g_clear_object(&c->texture);success(call);return;}
  auto* r=c->texture->renderer;
  if(g_strcmp0(name,"camera")==0){std::vector<float> m;if(!floats(field(args,"matrix"),16,m)){reject(call,"Invalid camera matrix");return;}FlValue* w=field(args,"width");FlValue* h=field(args,"height");if(!w||!h||fl_value_get_type(w)!=FL_VALUE_TYPE_INT||fl_value_get_type(h)!=FL_VALUE_TYPE_INT){reject(call,"Invalid viewport");return;}{std::lock_guard<std::mutex> camera_lock(r->camera_mutex);r->requested_width=std::clamp<int64_t>(fl_value_get_int(w),32,4096);r->requested_height=std::clamp<int64_t>(fl_value_get_int(h),32,4096);std::copy(m.begin(),m.end(),r->camera.begin());r->camera_updates++;}notify(c);success(call);return;}
  if(g_strcmp0(name,"scene")==0){
    const auto snapshot=snapshot_meshes(r);PreparedScene packet;std::string error;
    if(!prepare_scene(args,snapshot,packet,error)){reject(call,error.c_str());return;}
    auto* old=new Renderer();
    {
      std::lock_guard<std::mutex> lock(r->mutex);
      // Channel calls are serialized, but reject a stale preparation rather
      // than ever committing comparisons against a different mesh baseline.
      if(r->mesh_revision!=snapshot.revision){delete old;reject(call,"Scene mesh baseline changed");return;}
      commit_scene(r,old,packet);
    }
    retire(old);notify(c);success(call);return;
  }
  if(g_strcmp0(name,"mesh")==0){
    FlValue* id=field(args,"id");auto incoming=std::make_shared<Mesh>();
    if(!id||fl_value_get_type(id)!=FL_VALUE_TYPE_STRING||!decode_mesh(args,*incoming)){reject(call,"Invalid triangle mesh or texture");return;}
    std::string key=fl_value_get_string(id);const auto snapshot=snapshot_meshes(r);
    // Counts every resident mesh, including palettes the next scene commit
    // will retire. Only near the budget (many large textured palettes at
    // once) can this refuse an upload the incoming scene alone would fit.
    uint64_t total=incoming->rgba.size(),total_mat=incoming->materials.size();
    for(const auto& [k,m]:snapshot.meshes)if(k!=key){total+=m->rgba.size();total_mat+=m->materials.size();}
    if(total>128*1024*1024){reject(call,"Scene textures exceed 128 MiB");return;}
    if(total_mat>64*1024*1024){reject(call,"Scene materials exceed 64 MiB");return;}
    auto existing=snapshot.meshes.find(key);const bool changed=existing==snapshot.meshes.end()||!same_mesh(*existing->second,*incoming);
    auto* old=new Renderer();
    {
      std::lock_guard<std::mutex> lock(r->mutex);
      if(r->mesh_revision!=snapshot.revision){delete old;reject(call,"Scene mesh baseline changed");return;}
      old->context=r->context;if(changed)install_mesh(r,old,key,std::move(incoming));
    }
    retire(old);notify(c);success(call);return;
  }
  std::lock_guard<std::mutex> lock(r->mutex);
  if(g_strcmp0(name,"orientationProbe")==0){
    // Original two-colour texture, world +Y red and -Y blue. White vertex and
    // instance colours mean ignoring UVs/images cannot pass this real-GL probe.
    auto* old=new Renderer();old->context=r->context;old->groups=std::move(r->groups);old->meshes=std::move(r->meshes);{std::lock_guard<std::mutex> retired_lock(retired_mutex);retired.push_back(old);}
    std::vector<float> vertices;
    std::vector<float> coordinates;
    for(auto p:{std::array<float,3>{-0.8f,-0.8f,0.f},{0.8f,-0.8f,0.f},{0.8f,0.8f,0.f},{-0.8f,-0.8f,0.f},{0.8f,0.8f,0.f},{-0.8f,0.8f,0.f}}){vertices.insert(vertices.end(),p.begin(),p.end());vertices.insert(vertices.end(),{0.f,0.f,1.f,1.f,1.f,1.f,1.f});coordinates.insert(coordinates.end(),{0.5f,0.5f-p[1]/1.6f,0.f,1.f,1.f});}
    Mesh fixture{std::move(vertices),0};fixture.coordinates=std::move(coordinates);fixture.width=1;fixture.height=2;fixture.rgba={255,0,0,255,0,0,255,255};
    r->meshes.emplace("diagnostic:orientation",std::make_shared<Mesh>(std::move(fixture)));r->mesh_revision++;
    std::vector<float> instances;
    instances={1.f,0.f,0.f,0.f,0.f,1.f,0.f,0.f,0.f,0.f,1.f,0.f,0.f,0.f,0.f,1.f,1.f,0.f,0.f,0.f,1.f,0.f,0.f,0.f,1.f,1.f,1.f,1.f,1.f};
    r->groups.push_back(Group{"diagnostic:orientation",false,std::move(instances),0,0});r->scene_dirty=true;
    {std::lock_guard<std::mutex> camera_lock(r->camera_mutex);r->camera={1.f,0.f,0.f,0.f,0.f,1.f,0.f,0.f,0.f,0.f,1.f,0.f,0.f,0.f,0.f,1.f};}
    r->diagnostic_readback=true;notify(c);success(call);return;
  }
  if(g_strcmp0(name,"reset")==0){auto* old=new Renderer();old->context=r->context;old->meshes=std::move(r->meshes);old->groups=std::move(r->groups);{std::lock_guard<std::mutex> retired_lock(retired_mutex);retired.push_back(old);}r->meshes.clear();r->mesh_revision++;r->groups.clear();r->scene_dirty=true;notify(c);success(call);return;}
  if(g_strcmp0(name,"stats")==0){g_autoptr(FlValue) stats=fl_value_new_map();for(auto p:{std::pair<const char*,uint64_t>{"frames",r->frames},{"meshUploads",r->mesh_uploads},{"instanceUploads",r->instance_uploads},{"cameraUpdates",r->camera_updates},{"sceneUpdates",r->scene_updates},{"triangles",r->triangles},{"drawCalls",r->draw_calls},{"diagnosticPixels",r->diagnostic_pixels}})fl_value_set_string_take(stats,p.first,fl_value_new_int(p.second));fl_value_set_string_take(stats,"renderSubmitUs",fl_value_new_float(r->render_us));fl_value_set_string_take(stats,"driver",fl_value_new_string(r->driver.c_str()));fl_value_set_string_take(stats,"error",fl_value_new_string(r->error.c_str()));success(call,stats);return;}
  if(g_strcmp0(name,"diagnosticCapture")==0){r->diagnostic_readback=true;notify(c);success(call);return;}
  if(g_strcmp0(name,"orientationStats")==0){g_autoptr(FlValue) result=fl_value_new_map();fl_value_set_string_take(result,"topRedPixels",fl_value_new_int(r->orientation_top_red));fl_value_set_string_take(result,"bottomBluePixels",fl_value_new_int(r->orientation_bottom_blue));success(call,result);return;}
  fl_method_call_respond_not_implemented(call,nullptr);
}
void release_channel(gpointer data){auto* c=static_cast<Channel*>(data);if(c->texture){fl_texture_registrar_unregister_texture(c->registrar,FL_TEXTURE(c->texture));g_clear_object(&c->texture);}g_object_unref(c->registrar);delete c;}
}

void register_scene_texture(FlView* view){g_autoptr(FlStandardMethodCodec) codec=fl_standard_method_codec_new();g_autoptr(FlMethodChannel) channel=fl_method_channel_new(fl_engine_get_binary_messenger(fl_view_get_engine(view)),"invalid.domowik-spike/three-d",FL_METHOD_CODEC(codec));auto* data=new Channel{FL_TEXTURE_REGISTRAR(g_object_ref(fl_engine_get_texture_registrar(fl_view_get_engine(view))))};fl_method_channel_set_method_call_handler(channel,method,data,release_channel);}
