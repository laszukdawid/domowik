// Compile separately, never into the application. Exercise the actual packet
// preparation without a GL context or a Flutter engine, using original data.
#include "scene_texture.cc"
#include <limits>

static FlValue* packet() {
  auto* value=fl_value_new_map();
  fl_value_set_string_take(value,"nodes",fl_value_new_list());
  auto* meshes=fl_value_new_map();auto* mesh=fl_value_new_map();
  const float vertices[30]={};
  fl_value_set_string_take(mesh,"vertices",fl_value_new_float32_list(vertices,30));
  fl_value_set_string_take(meshes,"geometry:test",mesh);
  fl_value_set_string_take(value,"meshes",meshes);
  const double camera[16]={1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1};
  fl_value_set_string_take(value,"matrix",fl_value_new_float_list(camera,16));
  fl_value_set_string_take(value,"width",fl_value_new_int(800));
  fl_value_set_string_take(value,"height",fl_value_new_int(600));
  return value;
}

int main(int argc,char** argv) {
  g_test_init(&argc,&argv,nullptr);
  g_test_add_func("/scene/linear-light-beige",[]{
    if(!g_getenv("DOMOWIK_TEST_GL")){g_test_skip("Run with DOMOWIK_TEST_GL=1 under Xvfb for the pixel regression");return;}
    g_assert_true(gtk_init_check(nullptr,nullptr));
    auto* window=gtk_window_new(GTK_WINDOW_TOPLEVEL);auto* area=gtk_gl_area_new();
    gtk_gl_area_set_required_version(GTK_GL_AREA(area),3,2);
    gtk_container_add(GTK_CONTAINER(window),area);gtk_widget_show_all(window);
    gtk_gl_area_make_current(GTK_GL_AREA(area));
    g_assert_null(gtk_gl_area_get_error(GTK_GL_AREA(area)));
    auto* texture=reinterpret_cast<DomowikSceneTexture*>(g_object_new(domowik_scene_texture_get_type(),nullptr));
    auto* r=texture->renderer;r->requested_width=r->requested_height=32;
    r->camera={1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1};
    const auto decode=[](double v){return v<=0.04045?v/12.92:std::pow((v+0.055)/1.055,2.4);};
    const auto encode=[](double v){return v<=0.0031308?v*12.92:1.055*std::pow(v,1.0/2.4)-0.055;};
    // Alpha .25 is a glass door; .075 also includes the level ghost factor.
    for(float alpha:{1.f,0.25f,0.075f})for(bool textured:{false,true}){
      clear_gpu(r);r->meshes.clear();r->groups.clear();r->scene_dirty=true;
      std::vector<float> vertices;
      for(auto p:{std::array<float,3>{-0.8f,-0.8f,0.f},{0.8f,-0.8f,0.f},{0.8f,0.8f,0.f},{-0.8f,-0.8f,0.f},{0.8f,0.8f,0.f},{-0.8f,0.8f,0.f}}){
        vertices.insert(vertices.end(),p.begin(),p.end());vertices.insert(vertices.end(),{0,0,-1,1,1,1,1});
      }
      auto mesh=std::make_shared<Mesh>(std::move(vertices));
      if(textured){mesh->rgba={128,128,128,255};for(int i=0;i<6;i++)mesh->coordinates.insert(mesh->coordinates.end(),{0.5f,0.5f,0,0,0});}
      r->meshes.emplace("beige",mesh);
      r->groups.push_back(Group{"beige",alpha<1.f,{1,0,0,0,0,1,0,0,0,0,1,0,0,0,0.5f,1,1,0,0,0,1,0,0,0,1,232.f/255,220.f/255,196.f/255,alpha},0,0});
      uint32_t target,name,width,height;GError* error=nullptr;
      g_assert_true(populate(FL_TEXTURE_GL(texture),&target,&name,&width,&height,&error));g_assert_no_error(error);
      glBindFramebuffer(GL_FRAMEBUFFER,r->framebuffer);uint8_t pixel[4];glReadPixels(16,16,1,1,GL_RGBA,GL_UNSIGNED_BYTE,pixel);
      const double base[3]={232,220,196};
      const double background[3]={234./255.,229./255.,220./255.};
      const double fillLen=std::sqrt(0.32*0.32+0.34*0.34+0.88*0.88);
      const double fillNdotL=0.88/fillLen;
      const double hemi[3]={0.305,0.31,0.325};
      const double fillColor[3]={0.84,0.91,1.0};
      const double groundAo=0.86;
      for(int i=0;i<3;i++){
        const double irr=(hemi[i]+fillColor[i]*(0.18*fillNdotL))*groundAo;
        const double lit=encode(std::clamp(decode(base[i]/255)*(textured?decode(128./255):1)*irr,0.0,1.0));
        const double expected=(lit*alpha+background[i]*(1-alpha))*255;
        g_assert_cmpfloat(std::abs(pixel[i]-expected),<=,2.0);
      }
      g_assert_cmpuint(pixel[3],==,255);
    }
    clear_gpu(r);g_object_unref(texture);
    {std::lock_guard<std::mutex> lock(retired_mutex);for(auto* old:retired)delete old;retired.clear();}
    gtk_widget_destroy(window);
  });
  g_test_add_func("/scene/prepare-outside-render-lock",[]{
    Renderer renderer;
    auto mesh=std::make_shared<Mesh>(std::vector<float>(30,0));
    mesh->buffer=42;renderer.meshes.emplace("geometry:test",mesh);
    const auto snapshot=snapshot_meshes(&renderer);
    g_autoptr(FlValue) args=packet();
    std::lock_guard<std::mutex> render_busy(renderer.mutex);
    PreparedScene prepared;std::string error;
    g_assert_true(prepare_scene(args,snapshot,prepared,error));
    g_assert_true(prepared.meshes.empty()); // compare did not need the lock
    g_assert_cmpuint(mesh->buffer,==,42); // retain unchanged GPU allocation
    g_assert_cmpuint(prepared.camera.size(),==,16);
    g_assert_cmpint(prepared.width,==,800);
  });
  g_test_add_func("/scene/invalid-last-mesh-keeps-visible-scene",[]{
    Renderer renderer;auto mesh=std::make_shared<Mesh>(std::vector<float>(30,1));
    renderer.meshes.emplace("geometry:test",mesh);
    const auto snapshot=snapshot_meshes(&renderer);
    g_autoptr(FlValue) args=packet();
    auto* invalid=fl_value_new_map();const float vertices[30]={std::numeric_limits<float>::infinity()};
    fl_value_set_string_take(invalid,"vertices",fl_value_new_float32_list(vertices,30));
    fl_value_set_string_take(field(args,"meshes"),"geometry:invalid",invalid);
    PreparedScene prepared;std::string error;
    g_assert_false(prepare_scene(args,snapshot,prepared,error));
    g_assert_true(renderer.meshes.at("geometry:test")==mesh);
    g_assert_cmpfloat(mesh->vertices[0],==,1.f);
    g_assert_cmpuint(renderer.mesh_revision,==,snapshot.revision);
  });
  g_test_add_func("/scene/snapshot-owns-payload-after-replacement",[]{
    Renderer renderer;renderer.meshes.emplace("geometry:test",std::make_shared<Mesh>(std::vector<float>(30,1)));
    const auto snapshot=snapshot_meshes(&renderer);
    renderer.meshes.clear();renderer.mesh_revision++;
    g_autoptr(FlValue) args=packet();PreparedScene prepared;std::string error;
    g_assert_true(prepare_scene(args,snapshot,prepared,error));
    g_assert_cmpuint(prepared.meshes.size(),==,1);
    g_assert_cmpfloat(snapshot.meshes.at("geometry:test")->vertices[0],==,1.f);
    g_assert_cmpuint(renderer.mesh_revision,!=,snapshot.revision);
  });
  g_test_add_func("/scene/commit-retires-unreferenced-meshes",[]{
    Renderer renderer;
    for(const char* key:{"model:red","model:blue","geometry:test"})renderer.meshes.emplace(key,std::make_shared<Mesh>(std::vector<float>(30,1)));
    auto blue=renderer.meshes.at("model:blue");
    g_autoptr(FlValue) args=packet();
    const double identity[16]={1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1},normal[9]={1,0,0,0,1,0,0,0,1},color[4]={1,1,1,1};
    for(const char* key:{"model:blue","geometry:test"}){
      auto* node=fl_value_new_map();fl_value_set_string_take(node,"mesh",fl_value_new_string(key));
      fl_value_set_string_take(node,"matrix",fl_value_new_float_list(identity,16));
      fl_value_set_string_take(node,"normalMatrix",fl_value_new_float_list(normal,9));
      fl_value_set_string_take(node,"color",fl_value_new_float_list(color,4));
      fl_value_append_take(field(args,"nodes"),node);
    }
    const auto snapshot=snapshot_meshes(&renderer);PreparedScene prepared;std::string error;
    g_assert_true(prepare_scene(args,snapshot,prepared,error));
    Renderer old;commit_scene(&renderer,&old,prepared);
    // The superseded palette goes to the GL thread; the rest stays resident.
    g_assert_cmpuint(renderer.meshes.size(),==,2);
    g_assert_true(renderer.meshes.at("model:blue")==blue);
    g_assert_cmpuint(old.meshes.count("model:red"),==,1);
    g_assert_cmpuint(renderer.mesh_revision,!=,snapshot.revision);
  });
  g_test_add_func("/scene/transparent-draw-order",[]{
    Renderer renderer;
    for(const char* key:{"builtin:contact_shadow","builtin:wall","builtin:door_glass","geometry:floor:upper","geometry:floor:ground"}){
      renderer.meshes.emplace(key,std::make_shared<Mesh>(std::vector<float>(30,1)));
    }
    g_autoptr(FlValue) args=packet();
    const double identity[16]={1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1},normal[9]={1,0,0,0,1,0,0,0,1},color[4]={1,1,1,1};
    for(const auto& item:{
      std::pair<const char*,bool>{"builtin:contact_shadow",true},
      {"builtin:wall",false},
      {"builtin:door_glass",true},
      {"geometry:floor:upper",true},
      {"geometry:floor:ground",false},
    }){
      auto* node=fl_value_new_map();
      fl_value_set_string_take(node,"mesh",fl_value_new_string(item.first));
      fl_value_set_string_take(node,"transparent",fl_value_new_bool(item.second));
      fl_value_set_string_take(node,"matrix",fl_value_new_float_list(identity,16));
      fl_value_set_string_take(node,"normalMatrix",fl_value_new_float_list(normal,9));
      fl_value_set_string_take(node,"color",fl_value_new_float_list(color,4));
      fl_value_append_take(field(args,"nodes"),node);
    }
    const auto snapshot=snapshot_meshes(&renderer);PreparedScene prepared;std::string error;
    g_assert_true(prepare_scene(args,snapshot,prepared,error));
    g_assert_cmpuint(prepared.groups.size(),==,5);
    g_assert_cmpstr(prepared.groups[0].mesh.c_str(),==,"builtin:wall");
    g_assert_false(prepared.groups[0].transparent);
    g_assert_cmpstr(prepared.groups[1].mesh.c_str(),==,"geometry:floor:ground");
    g_assert_false(prepared.groups[1].transparent);
    g_assert_cmpstr(prepared.groups[2].mesh.c_str(),==,"geometry:floor:upper");
    g_assert_true(prepared.groups[2].transparent);
    g_assert_cmpstr(prepared.groups[3].mesh.c_str(),==,"builtin:contact_shadow");
    g_assert_true(prepared.groups[3].transparent);
    g_assert_cmpstr(prepared.groups[4].mesh.c_str(),==,"builtin:door_glass");
    g_assert_true(prepared.groups[4].transparent);
  });
  g_test_add_func("/scene/pbr-materials-decode-and-cache-invalidation",[]{
    // Untextured PBR mesh with valid 8 * vertex_count materials bytes decodes cleanly.
    const float vertices[30]={};
    const uint8_t chrome[24]={
      245,33,0,1,0,0,0,0,
      245,33,0,1,0,0,0,0,
      245,33,0,1,0,0,0,0,
    };
    const uint8_t matte[24]={
      0,217,0,1,0,0,0,0,
      0,217,0,1,0,0,0,0,
      0,217,0,1,0,0,0,0,
    };
    auto make_mesh=[&](const uint8_t* mat,size_t mat_len){
      auto* m=fl_value_new_map();
      fl_value_set_string_take(m,"vertices",fl_value_new_float32_list(vertices,30));
      if(mat){fl_value_set_string_take(m,"materials",fl_value_new_uint8_list(mat,mat_len));}
      return m;
    };
    g_autoptr(FlValue) valid=make_mesh(chrome,24);
    Mesh decoded_chrome;
    g_assert_true(decode_mesh(valid,decoded_chrome));
    g_assert_cmpuint(decoded_chrome.materials.size(),==,24);
    g_assert_cmpuint(decoded_chrome.materials[0],==,245);
    g_assert_cmpuint(decoded_chrome.materials[3],==,1);

    // Wrong length or wrong type is rejected.
    g_autoptr(FlValue) short_mat=make_mesh(chrome,16);
    Mesh bad;
    g_assert_false(decode_mesh(short_mat,bad));
    g_autoptr(FlValue) wrong_type=fl_value_new_map();
    fl_value_set_string_take(wrong_type,"vertices",fl_value_new_float32_list(vertices,30));
    fl_value_set_string_take(wrong_type,"materials",fl_value_new_string("bad"));
    g_assert_false(decode_mesh(wrong_type,bad));

    // same_mesh detects material-only changes and presence/absence of materials.
    g_autoptr(FlValue) valid_matte=make_mesh(matte,24);
    Mesh decoded_matte;
    g_assert_true(decode_mesh(valid_matte,decoded_matte));
    g_autoptr(FlValue) plain_val=make_mesh(nullptr,0);
    Mesh decoded_plain;
    g_assert_true(decode_mesh(plain_val,decoded_plain));
    g_assert_true(same_mesh(decoded_chrome,decoded_chrome));
    g_assert_false(same_mesh(decoded_chrome,decoded_matte));
    g_assert_false(same_mesh(decoded_chrome,decoded_plain));
  });
  g_test_add_func("/scene/camera-world-pos",[]{
    const std::array<float,16> id={1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1};
    const auto ortho=camera_world_pos(id);
    g_assert_cmpfloat(ortho[3],==,0.f);
    g_assert_cmpfloat(std::abs(ortho[2]+1.f),<=,1e-5f);

    // Simple perspective projection looking down -Z from eye=(0, 2, 5).
    const float n=0.1f,f=100.f,cot=1.7320508f;
    const std::array<float,16> proj={
      cot,0,0,0,
      0,cot,0,0,
      0,0,(f+n)/(n-f),-1,
      0,0,2*f*n/(n-f),0,
    };
    const std::array<float,16> view={
      1,0,0,0,
      0,1,0,0,
      0,0,1,0,
      0,-2,-5,1,
    };
    std::array<float,16> vp{};
    for(int c=0;c<4;++c)for(int r=0;r<4;++r){
      float s=0.f;for(int k=0;k<4;++k)s+=proj[k*4+r]*view[c*4+k];vp[c*4+r]=s;
    }
    const auto persp=camera_world_pos(vp);
    g_assert_cmpfloat(persp[3],==,1.f);
    g_assert_cmpfloat(std::abs(persp[0]-0.f),<=,1e-3f);
    g_assert_cmpfloat(std::abs(persp[1]-2.f),<=,1e-3f);
    g_assert_cmpfloat(std::abs(persp[2]-5.f),<=,1e-3f);
  });
  g_test_add_func("/scene/finish-decode-and-cache-invalidation",[]{
    const float vertices[30]={};
    auto make_finish=[](const char* pattern,double roughness,double mod_x){
      auto* f=fl_value_new_map();
      fl_value_set_string_take(f,"pattern",fl_value_new_string(pattern));
      const double mod[2]={mod_x,0.6};
      fl_value_set_string_take(f,"moduleM",fl_value_new_float_list(mod,2));
      fl_value_set_string_take(f,"groutM",fl_value_new_float(0.003));
      const double grout[3]={0.72,0.70,0.66};
      fl_value_set_string_take(f,"groutColor",fl_value_new_float_list(grout,3));
      fl_value_set_string_take(f,"rotationRad",fl_value_new_float(0.0));
      fl_value_set_string_take(f,"roughness",fl_value_new_float(roughness));
      fl_value_set_string_take(f,"seed",fl_value_new_int(42));
      fl_value_set_string_take(f,"floorTopOnly",fl_value_new_bool(true));
      const double orig[3]={0,0,0},u[3]={1,0,0},v[3]={0,0,-1};
      fl_value_set_string_take(f,"uvOrigin",fl_value_new_float_list(orig,3));
      fl_value_set_string_take(f,"uvUAxis",fl_value_new_float_list(u,3));
      fl_value_set_string_take(f,"uvVAxis",fl_value_new_float_list(v,3));
      return f;
    };
    auto make_mesh=[&](FlValue* finish){
      auto* m=fl_value_new_map();
      fl_value_set_string_take(m,"vertices",fl_value_new_float32_list(vertices,30));
      if(finish)fl_value_set_string_take(m,"finish",finish);
      return m;
    };
    g_autoptr(FlValue) m_tile=make_mesh(make_finish("ceramic-tile",0.35,0.6));
    g_autoptr(FlValue) m_wood=make_mesh(make_finish("wood-plank",0.48,0.18));
    g_autoptr(FlValue) m_plain=make_mesh(nullptr);
    Mesh tile,wood,plain;
    g_assert_true(decode_mesh(m_tile,tile));
    g_assert_true(decode_mesh(m_wood,wood));
    g_assert_true(decode_mesh(m_plain,plain));
    g_assert_cmpint(tile.finish.pattern,==,2);
    g_assert_cmpint(wood.finish.pattern,==,5);
    g_assert_cmpint(plain.finish.pattern,==,0);
    g_assert_true(same_mesh(tile,tile));
    g_assert_false(same_mesh(tile,wood));
    g_assert_false(same_mesh(tile,plain));

    // Invalid pattern or out-of-range roughness/module is rejected cleanly.
    g_autoptr(FlValue) m_bad_pat=make_mesh(make_finish("unknown-pattern",0.5,0.6));
    g_autoptr(FlValue) m_bad_rough=make_mesh(make_finish("ceramic-tile",1.5,0.6));
    g_autoptr(FlValue) m_bad_mod=make_mesh(make_finish("ceramic-tile",0.5,0.0));
    Mesh bad;
    g_assert_false(decode_mesh(m_bad_pat,bad));
    g_assert_false(decode_mesh(m_bad_rough,bad));
    g_assert_false(decode_mesh(m_bad_mod,bad));

    // Transparent pass ordering places finish floor zones ahead of contact shadows.
    g_assert_cmpint(transparent_pass_rank("geometry:finish:floor:l0:z0"),==,0);
    g_assert_cmpint(transparent_pass_rank("builtin:contact_shadow"),==,1);
    g_assert_cmpint(transparent_pass_rank("builtin:door_glass"),==,2);
  });
  g_test_add_func("/scene/render-options-decoding",[]{
    Renderer renderer;
    const auto snapshot=snapshot_meshes(&renderer);
    g_autoptr(FlValue) args=packet();
    fl_value_set_string_take(args,"shadowsEnabled",fl_value_new_bool(true));
    fl_value_set_string_take(args,"finishDetail",fl_value_new_int(2));
    fl_value_set_string_take(args,"specularEnabled",fl_value_new_bool(false));
    PreparedScene prepared;std::string error;
    g_assert_true(prepare_scene(args,snapshot,prepared,error));
    g_assert_true(prepared.has_render_options);
    g_assert_true(prepared.shadows_enabled);
    g_assert_cmpint(prepared.finish_detail,==,2);
    g_assert_false(prepared.specular_enabled);
  });
  g_test_add_func("/scene/gl/persistent-vaos-and-shadows",[]{
    if(!g_getenv("DOMOWIK_TEST_GL")){g_test_skip("Run with DOMOWIK_TEST_GL=1 under Xvfb");return;}
    g_assert_true(gtk_init_check(nullptr,nullptr));
    auto* window=gtk_window_new(GTK_WINDOW_TOPLEVEL);auto* area=gtk_gl_area_new();
    gtk_gl_area_set_required_version(GTK_GL_AREA(area),3,2);
    gtk_container_add(GTK_CONTAINER(window),area);gtk_widget_show_all(window);
    gtk_gl_area_make_current(GTK_GL_AREA(area));
    g_assert_null(gtk_gl_area_get_error(GTK_GL_AREA(area)));
    auto* texture=reinterpret_cast<DomowikSceneTexture*>(g_object_new(domowik_scene_texture_get_type(),nullptr));
    auto* r=texture->renderer;r->requested_width=r->requested_height=64;
    r->camera=kIdentityMat4;

    auto make_quad=[](float y,float size){
      std::vector<float> verts;
      for(auto p:{std::array<float,3>{-size,y,-size},{size,y,-size},{size,y,size},
                  {-size,y,-size},{size,y,size},{-size,y,size}}){
        verts.insert(verts.end(),p.begin(),p.end());
        verts.insert(verts.end(),{0.f,1.f,0.f,1.f,1.f,1.f,1.f});
      }
      return verts;
    };
    auto make_instance=[](float tx,float ty,float tz){
      return std::vector<float>{
        1,0,0,0, 0,1,0,0, 0,0,1,0, tx,ty,tz,1,
        1,0,0, 0,1,0, 0,0,1,
        0.82f,0.74f,0.62f,1.f
      };
    };

    // Build a procedural ceramic-tile floor quad + opaque shadow caster quad above it.
    auto floor_mesh=std::make_shared<Mesh>(make_quad(0.f,0.8f));
    floor_mesh->finish.pattern=2; // ceramic-tile
    floor_mesh->finish.module_m={0.4f,0.4f};
    floor_mesh->finish.grout_m=0.008f;
    floor_mesh->finish.grout_color={0.55f,0.52f,0.48f};
    floor_mesh->finish.roughness=0.35f;
    floor_mesh->finish.floor_top_only=true;
    auto caster_mesh=std::make_shared<Mesh>(make_quad(0.4f,0.25f));

    r->meshes.emplace("geometry:finish:floor:l0:z0",floor_mesh);
    r->meshes.emplace("caster",caster_mesh);
    r->groups={
      Group{"geometry:finish:floor:l0:z0",false,make_instance(0.f,0.f,0.f),0,0},
      Group{"caster",false,make_instance(0.f,0.f,0.f),0,0},
    };
    update_shadow_caster_state(r);
    r->requested_shadows_enabled=false;
    r->requested_finish_detail=0; // Fast simplified finish
    r->requested_specular_enabled=false;
    r->scene_dirty=true;

    uint32_t target,name,width,height;GError* error=nullptr;
    g_assert_true(populate(FL_TEXTURE_GL(texture),&target,&name,&width,&height,&error));
    g_assert_no_error(error);
    g_assert_cmpuint(r->vao_allocations,==,2);
    g_assert_cmpuint(r->shadow_passes,==,0); // Fast/Standard never renders shadow pass
    g_assert_cmpuint(glGetError(),==,GL_NO_ERROR);

    // Enable Realistic settled mode (shadows + enhanced finish): renders shadow pass ONCE.
    r->requested_shadows_enabled=true;
    r->requested_finish_detail=2;
    r->requested_specular_enabled=true;
    g_assert_true(populate(FL_TEXTURE_GL(texture),&target,&name,&width,&height,&error));
    g_assert_no_error(error);
    g_assert_cmpuint(r->shadow_passes,==,1);
    g_assert_false(r->shadow_dirty);
    g_assert_cmpuint(r->vao_allocations,==,2); // no VAO realloc on camera/options change
    g_assert_cmpuint(glGetError(),==,GL_NO_ERROR);

    // Camera-only orbit frames MUST NOT rebuild shadow map or reallocate VAOs.
    for(int i=0;i<5;++i){
      r->camera[12]=0.05f*static_cast<float>(i+1);
      g_assert_true(populate(FL_TEXTURE_GL(texture),&target,&name,&width,&height,&error));
      g_assert_no_error(error);
    }
    g_assert_cmpuint(r->shadow_passes,==,1);
    g_assert_cmpuint(r->vao_allocations,==,2);

    // In-place caster transform update: reuses persistent VAO via glBufferSubData
    // and invalidates shadow map cleanly -> shadow_passes increments to 2.
    const uint64_t uploads_before=r->instance_uploads;
    const uint64_t subdata_before=r->instance_subdata_updates;
    r->groups[1].instances=make_instance(0.2f,0.f,0.f);
    update_shadow_caster_state(r);
    r->scene_dirty=true;
    g_assert_true(populate(FL_TEXTURE_GL(texture),&target,&name,&width,&height,&error));
    g_assert_no_error(error);
    g_assert_cmpuint(r->vao_allocations,==,2); // persistent VAO reused!
    g_assert_cmpuint(r->instance_subdata_updates,==,subdata_before+1);
    g_assert_cmpuint(r->instance_uploads,==,uploads_before+1); // unchanged floor skipped!
    g_assert_cmpuint(r->shadow_passes,==,2);

    // Geometric capacity growth (1 -> 3 instances) grows VBO cleanly WITHOUT reallocating VAO.
    std::vector<float> three=make_instance(0.2f,0.f,0.f);
    const auto second=make_instance(-0.2f,0.f,0.f);
    const auto third=make_instance(0.f,0.f,0.2f);
    three.insert(three.end(),second.begin(),second.end());
    three.insert(three.end(),third.begin(),third.end());
    r->groups[1].instances=std::move(three);
    update_shadow_caster_state(r);
    r->scene_dirty=true;
    g_assert_true(populate(FL_TEXTURE_GL(texture),&target,&name,&width,&height,&error));
    g_assert_no_error(error);
    g_assert_cmpuint(r->vao_allocations,==,2);
    g_assert_cmpuint(r->shadow_passes,==,3);
    g_assert_cmpuint(glGetError(),==,GL_NO_ERROR);

    // Subsequent update within grown capacity (2 instances) uses glBufferSubData!
    const uint64_t subdata_after_grow=r->instance_subdata_updates;
    std::vector<float> two=make_instance(0.15f,0.f,0.f);
    two.insert(two.end(),second.begin(),second.end());
    r->groups[1].instances=std::move(two);
    update_shadow_caster_state(r);
    r->scene_dirty=true;
    g_assert_true(populate(FL_TEXTURE_GL(texture),&target,&name,&width,&height,&error));
    g_assert_no_error(error);
    g_assert_cmpuint(r->vao_allocations,==,2);
    g_assert_cmpuint(r->instance_subdata_updates,==,subdata_after_grow+1);
    g_assert_cmpuint(glGetError(),==,GL_NO_ERROR);

    clear_gpu(r);g_object_unref(texture);
    {std::lock_guard<std::mutex> lock(retired_mutex);for(auto* old:retired)delete old;retired.clear();}
    gtk_widget_destroy(window);
  });
  return g_test_run();
}
