/** Borrowed SenaSceneTexture/Draw views from the native WASM32 C ABI. */
export function createRenderer(module, canvas, onFailure) {
  const gl = canvas.getContext('webgl2', {alpha:false, antialias:false, depth:false, stencil:false, preserveDrawingBuffer:true});
  if (!gl) throw new Error('SOFTPAL_WEBGL2_REQUIRED');
  const wave = `vec2 wave(vec2 p,float phase){
    vec2 angle=fract((p*512.0+phase*512.0)*0.0019531245343387127+0.25)*6.2831854820251465-3.1415927410125732;
    vec2 s=angle*angle;vec2 v=s*(-2.5239850742764247e-7)+2.476090048730839e-5;
    v=s*v-0.001388839678838849;v=s*v+0.04166664183139801;v=s*v-0.5;return s*v+1.0;
  }`;
  const vertex = `#version 300 es
    precision highp float;
    layout(location=0) in vec2 position;layout(location=1) in vec2 texcoord;layout(location=2) in vec2 local;
    uniform vec2 resolution,axisX,axisY,center,origin;uniform float targetFlip;uniform vec4 raster;out vec2 uv;
    ${wave}
    void main(){vec2 p=position;if(raster.w!=0.0){vec2 q=local+wave(local.yx*0.5,raster.x)*raster.yz*0.1;p=center+axisX*q.x+axisY*q.y;}
      p-=origin;float y=p.y*2.0/resolution.y-1.0;
      gl_Position=vec4(p.x*2.0/resolution.x-1.0,targetFlip!=0.0?y:-y,0.0,1.0);uv=texcoord;}`;
  const fragment = `#version 300 es
    precision highp float;uniform sampler2D pixels;uniform vec4 tint,raster;uniform float accumulate,premultiplied,filtered,alphaWeighted;uniform ivec4 sampleBounds;in vec2 uv;out vec4 outputColor;
    ${wave}
    vec4 texel(ivec2 p){vec4 c=texelFetch(pixels,clamp(p,sampleBounds.xy,sampleBounds.zw),0);
      if(alphaWeighted!=0.0&&premultiplied==0.0)c.rgb*=c.a;return c;}
    vec4 minified(vec2 at){vec2 p=clamp(at*vec2(textureSize(pixels,0))-0.5,vec2(sampleBounds.xy),vec2(sampleBounds.zw)),f=fract(p);ivec2 b=ivec2(floor(p));
      vec4 c=mix(mix(texel(b),texel(b+ivec2(1,0)),f.x),mix(texel(b+ivec2(0,1)),texel(b+ivec2(1,1)),f.x),f.y);
      if(alphaWeighted!=0.0||premultiplied!=0.0)c.rgb=c.a>0.0?c.rgb/c.a:vec3(0.0);return c;}
    void main(){vec2 at=uv;if(raster.w!=0.0)at+=wave(uv.yx,raster.x)*raster.yz*0.1;vec4 color=filtered!=0.0?minified(at):texture(pixels,at);
      if(premultiplied!=0.0&&filtered==0.0){float a=floor(color.a*255.0+0.5);color.rgb=a>0.0?floor((floor(color.rgb*255.0+0.5)*255.0+floor(a*0.5))/a)/255.0:vec3(0.0);}
      outputColor=color*tint;
      if(accumulate!=0.0){outputColor.rgb=floor(clamp(outputColor.rgb*outputColor.a,0.0,1.0)*255.0+0.5)/255.0;outputColor.a=floor(clamp(outputColor.a,0.0,1.0)*255.0+0.5)/255.0;}}`;
  const shaders = [];
  const compile = (type, source) => {
    const shader = gl.createShader(type); gl.shaderSource(shader, source); gl.compileShader(shader); shaders.push(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error('SOFTPAL_SHADER_FAILED:'+gl.getShaderInfoLog(shader));
    return shader;
  };
  const program = gl.createProgram();gl.attachShader(program,compile(gl.VERTEX_SHADER,vertex));gl.attachShader(program,compile(gl.FRAGMENT_SHADER,fragment));gl.linkProgram(program);
  if (!gl.getProgramParameter(program,gl.LINK_STATUS)) throw new Error('SOFTPAL_SHADER_LINK_FAILED:'+gl.getProgramInfoLog(program));
  gl.useProgram(program);
  const uniforms = Object.fromEntries(['resolution','axisX','axisY','center','origin','targetFlip','raster','tint','pixels','accumulate','premultiplied','filtered','alphaWeighted','sampleBounds'].map(name=>[name,gl.getUniformLocation(program,name)]));
  gl.uniform1i(uniforms.pixels,0);
  const buffer = gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,buffer);
  for(let i=0;i<3;i++){gl.enableVertexAttribArray(i);gl.vertexAttribPointer(i,2,gl.FLOAT,false,24,i*8);}
  const textures = new Map(), descriptor = module._malloc(272), vertices = new Float32Array(36), maxTexture = gl.getParameter(gl.MAX_TEXTURE_SIZE);
  const upload = (texture,width,height,rgba,update=false) => {
    if (width>maxTexture||height>maxTexture) throw new Error('SOFTPAL_TEXTURE_TOO_LARGE');
    gl.bindTexture(gl.TEXTURE_2D,texture);
    if (update && rgba) {
      gl.texSubImage2D(gl.TEXTURE_2D,0,0,0,width,height,gl.RGBA,gl.UNSIGNED_BYTE,rgba);
      return;
    }
    gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_WRAP_S,gl.CLAMP_TO_EDGE);gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_WRAP_T,gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.NEAREST);gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MAG_FILTER,gl.NEAREST);
    gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,width,height,0,gl.RGBA,gl.UNSIGNED_BYTE,rgba);
  };
  const white = {texture:gl.createTexture(),width:1,height:1};upload(white.texture,1,1,new Uint8Array([255,255,255,255]));
  const contextLost = event => {event.preventDefault();onFailure?.(new Error('SOFTPAL_WEBGL_CONTEXT_LOST'));};
  canvas.addEventListener('webglcontextlost',contextLost);
  const order=[0,1,2,0,2,3], locals=[[-1,1],[1,1],[1,-1],[-1,-1]];
  const remove = texture => {if(texture.framebuffer)gl.deleteFramebuffer(texture.framebuffer);gl.deleteTexture(texture.texture);};
  const target = (framebuffer,width,height,x=0,y=0) => {
    gl.bindFramebuffer(gl.FRAMEBUFFER,framebuffer);gl.viewport(0,0,width,height);
    gl.uniform2f(uniforms.resolution,width,height);gl.uniform2f(uniforms.origin,x,y);
    // Store FBO rows in the same top-down order as uploaded native textures.
    gl.uniform1f(uniforms.targetFlip,framebuffer?1:0);
  };
  const draw = (sourceBuffer,pointer,accumulate=false) => {
    const view=new DataView(sourceBuffer,pointer,120),id=view.getBigUint64(0,true),data=new Float32Array(sourceBuffer,pointer+8,24);
    const texture=id===0n?white:textures.get(id);if(!texture)throw new Error('SOFTPAL_DRAW_TEXTURE_MISSING');
    const quad=data.slice(0,8),uv=data.slice(8,16),tint=data.slice(16,20),raster=data.slice(20,24);
    const mode=view.getUint32(108,true),rgb=view.getUint32(116,true)!==0;
    const sourceWidth=Math.abs(uv[2]-uv[0])*texture.width,sourceHeight=Math.abs(uv[7]-uv[1])*texture.height;
    const filtered=Math.hypot(quad[2]-quad[0],quad[3]-quad[1])+0.001<sourceWidth||Math.hypot(quad[6]-quad[0],quad[7]-quad[1])+0.001<sourceHeight;
    // Interpolate coverage-weighted texels before blending, without another
    // texture allocation or letting a filter footprint escape an atlas cell.
    if(filtered){
      const low=(value,size)=>Math.max(0,Math.min(size-1,Math.floor(value*size+0.0001)));
      const high=(value,size)=>Math.max(0,Math.min(size-1,Math.ceil(value*size-0.0001)-1));
      gl.uniform4i(uniforms.sampleBounds,low(Math.min(...uv.filter((_,i)=>i%2===0)),texture.width),low(Math.min(...uv.filter((_,i)=>i%2===1)),texture.height),high(Math.max(...uv.filter((_,i)=>i%2===0)),texture.width),high(Math.max(...uv.filter((_,i)=>i%2===1)),texture.height));
    }
    gl.uniform1f(uniforms.filtered,filtered?1:0);
    gl.uniform1f(uniforms.alphaWeighted,accumulate||(!view.getUint32(112,true)&&mode<=2)?1:0);
    let smooth=false;
    if(view.getUint32(104,true)&&!raster[3]&&!accumulate)smooth=Math.hypot(quad[2]-quad[0],quad[3]-quad[1])>Math.abs(uv[2]-uv[0])*texture.width*1.1||Math.hypot(quad[6]-quad[0],quad[7]-quad[1])>Math.abs(uv[7]-uv[1])*texture.height*1.1;
    if(smooth&&!filtered){const x=Math.min(0.5/texture.width,Math.abs(uv[2]-uv[0])*0.25),y=Math.min(0.5/texture.height,Math.abs(uv[7]-uv[1])*0.25);for(const corner of [0,3])uv[corner*2]+=x;for(const corner of [1,2])uv[corner*2]-=x;for(const corner of [0,1])uv[corner*2+1]+=y;for(const corner of [2,3])uv[corner*2+1]-=y;}
    gl.bindTexture(gl.TEXTURE_2D,texture.texture);gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,smooth?gl.LINEAR:gl.NEAREST);gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MAG_FILTER,smooth?gl.LINEAR:gl.NEAREST);
    if(rgb||mode===11)tint[0]=tint[1]=tint[2]=1;
    gl.uniform1f(uniforms.accumulate,accumulate?1:0);gl.uniform1f(uniforms.premultiplied,texture.premultiplied?1:0);
    gl.uniform4fv(uniforms.tint,tint);gl.uniform4fv(uniforms.raster,raster);
    gl.uniform2f(uniforms.axisX,(quad[2]-quad[0])/2,(quad[3]-quad[1])/2);gl.uniform2f(uniforms.axisY,(quad[0]-quad[6])/2,(quad[1]-quad[7])/2);gl.uniform2f(uniforms.center,(quad[0]+quad[4])/2,(quad[1]+quad[5])/2);
    if(!accumulate&&(view.getUint32(112,true)||mode===11))gl.disable(gl.BLEND);else gl.enable(gl.BLEND);
    let src=gl.SRC_ALPHA,dst=gl.ONE_MINUS_SRC_ALPHA,op=gl.FUNC_ADD;
    if(accumulate){src=dst=gl.ONE;}
    else if(mode===2)dst=gl.ONE;else if(mode===3||mode===5){src=gl.ZERO;dst=gl.SRC_COLOR;}else if(mode===4){src=gl.ZERO;dst=gl.DST_COLOR;}else if(mode===6){src=gl.ONE_MINUS_DST_COLOR;dst=gl.ONE;}else if(mode>=7&&mode<=10){src=dst=gl.ONE;op=mode===7?gl.MIN:mode===8?gl.MAX:mode===10?gl.FUNC_REVERSE_SUBTRACT:gl.FUNC_ADD;}
    gl.blendEquationSeparate(op,gl.FUNC_ADD);gl.blendFuncSeparate(src,dst,gl.ONE,accumulate?gl.ONE:gl.ONE_MINUS_SRC_ALPHA);
    for(let j=0;j<6;j++){const k=order[j];vertices.set([quad[k*2],quad[k*2+1],uv[k*2],uv[k*2+1],...locals[k]],j*6);}
    gl.bindBuffer(gl.ARRAY_BUFFER,buffer);gl.bufferData(gl.ARRAY_BUFFER,vertices,gl.STREAM_DRAW);gl.drawArrays(gl.TRIANGLES,0,6);
  };
  let presented=false,lastWidth=0,lastHeight=0,lastDrawCount=-1,lastDraws=new Uint8Array(0),curDraws=new Uint8Array(0);
  const lastClear=new Float32Array(4);
  return {
    render(handle,width,height) {
      let sceneDirty=!presented||canvas.width!==width||canvas.height!==height||lastWidth!==width||lastHeight!==height;
      const seen=new Set();
      for(let i=0,n=module._sena_host_scene_texture_count(handle);i<n;i++){
        if(!module._sena_host_scene_texture(handle,i,descriptor))throw new Error('SOFTPAL_TEXTURE_VIEW_INVALID');
        const view=new DataView(module.HEAPU8.buffer,descriptor,32),id=view.getBigUint64(0,true),generation=view.getBigUint64(8,true);
        const w=view.getUint32(16,true),h=view.getUint32(20,true),pointer=view.getUint32(24,true),length=view.getUint32(28,true);
        if(!w||!h||w*h*4!==length||pointer+length>module.HEAPU8.length)throw new Error('SOFTPAL_TEXTURE_VIEW_INVALID');
        let texture=textures.get(id);
        const isNew=!texture;
        if(isNew){texture={texture:gl.createTexture(),width:0,height:0};textures.set(id,texture);}
        if(isNew||texture.generation!==generation||texture.width!==w||texture.height!==h){
          const sameSize=!isNew&&texture.width===w&&texture.height===h;
          upload(texture.texture,w,h,module.HEAPU8.subarray(pointer,pointer+length),sameSize);
          texture.width=w;texture.height=h;texture.generation=generation;sceneDirty=true;
        }
        seen.add(id);
      }
      for(let i=0,n=module._sena_host_scene_crossfade_count(handle);i<n;i++){
        if(!module._sena_host_scene_crossfade(handle,i,descriptor))throw new Error('SOFTPAL_CROSSFADE_VIEW_INVALID');
        const view=new DataView(module.HEAPU8.buffer,descriptor,272),id=view.getBigUint64(0,true),generation=view.getBigUint64(8,true);
        const [x,y,w,h]=new Float32Array(module.HEAPU8.buffer,descriptor+16,4);
        if(!Number.isInteger(w)||!Number.isInteger(h)||w<1||h<1||w>maxTexture||h>maxTexture)throw new Error('SOFTPAL_CROSSFADE_VIEW_INVALID');
        let texture=textures.get(id);
        if(!texture){texture={texture:gl.createTexture(),framebuffer:gl.createFramebuffer(),premultiplied:true};textures.set(id,texture);}
        if(texture.generation!==generation||texture.width!==w||texture.height!==h){
          gl.useProgram(program);
          if(texture.width!==w||texture.height!==h){
            upload(texture.texture,w,h,null);gl.bindFramebuffer(gl.FRAMEBUFFER,texture.framebuffer);
            gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,texture.texture,0);
            if(gl.checkFramebufferStatus(gl.FRAMEBUFFER)!==gl.FRAMEBUFFER_COMPLETE)throw new Error('SOFTPAL_CROSSFADE_FRAMEBUFFER_FAILED');
          }
          target(texture.framebuffer,w,h,x,y);gl.clearColor(0,0,0,0);gl.clear(gl.COLOR_BUFFER_BIT);
          draw(module.HEAPU8.buffer,descriptor+32,true);draw(module.HEAPU8.buffer,descriptor+152,true);
          texture.width=w;texture.height=h;texture.generation=generation;sceneDirty=true;
        }
        seen.add(id);
      }
      for(const [id,texture] of textures)if(!seen.has(id)){remove(texture);textures.delete(id);sceneDirty=true;}
      const clear=module._sena_host_scene_clear_color(handle);
      let cr=0,cg=0,cb=0,ca=1;
      if(clear){const color=new Float32Array(module.HEAPU8.buffer,clear,4);cr=color[0];cg=color[1];cb=color[2];ca=color[3];}
      if(cr!==lastClear[0]||cg!==lastClear[1]||cb!==lastClear[2]||ca!==lastClear[3])sceneDirty=true;
      const drawCount=module._sena_host_scene_draw_count(handle);
      if(drawCount!==lastDrawCount)sceneDirty=true;
      const drawBytes=drawCount*120;
      if(curDraws.byteLength<drawBytes)curDraws=new Uint8Array(Math.max(drawBytes,120*32));
      for(let i=0;i<drawCount;i++){
        if(!module._sena_host_scene_draw(handle,i,descriptor))throw new Error('SOFTPAL_DRAW_VIEW_INVALID');
        curDraws.set(module.HEAPU8.subarray(descriptor,descriptor+120),i*120);
      }
      if(!sceneDirty){
        for(let i=0;i<drawBytes;i++)if(curDraws[i]!==lastDraws[i]){sceneDirty=true;break;}
      }
      if(!sceneDirty)return;
      if(canvas.width!==width)canvas.width=width;if(canvas.height!==height)canvas.height=height;canvas.style.aspectRatio=width+' / '+height;
      gl.useProgram(program);
      target(null,width,height);
      gl.clearColor(cr,cg,cb,ca);
      gl.clear(gl.COLOR_BUFFER_BIT);
      for(let i=0;i<drawCount;i++)draw(curDraws.buffer,i*120);
      gl.flush();
      if(lastDraws.byteLength<drawBytes)lastDraws=new Uint8Array(curDraws.byteLength);
      lastDraws.set(curDraws.subarray(0,drawBytes),0);
      lastDrawCount=drawCount;lastClear[0]=cr;lastClear[1]=cg;lastClear[2]=cb;lastClear[3]=ca;
      lastWidth=width;lastHeight=height;presented=true;
    },
    close(){canvas.removeEventListener('webglcontextlost',contextLost);for(const texture of textures.values())remove(texture);textures.clear();gl.deleteTexture(white.texture);gl.deleteBuffer(buffer);gl.deleteProgram(program);for(const shader of shaders)gl.deleteShader(shader);module._free(descriptor);},
  };
}
