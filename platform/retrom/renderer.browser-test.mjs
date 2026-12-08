import {createRenderer} from './renderer.mjs';
export function checkRenderer() {
  const canvas=document.createElement('canvas'),memory=new ArrayBuffer(4096),heap=new Uint8Array(memory);
  let generation=1,solid=false,freed=0;
  const module={HEAPU8:heap,_malloc:()=>256,_free:()=>{freed++;},
    _sena_host_scene_crossfade_count:()=>0,
    _sena_host_scene_texture_count:()=>1,
    _sena_host_scene_texture:(_handle,_index,pointer)=>{
      const v=new DataView(memory,pointer,32);v.setBigUint64(0,1n,true);v.setBigUint64(8,BigInt(generation),true);
      for(const [at,value]of[[16,2],[20,2],[24,1024],[28,16]])v.setUint32(at,value,true);return 1;
    },
    _sena_host_scene_clear_color:()=>800,_sena_host_scene_draw_count:()=>1,
    _sena_host_scene_draw:(_handle,_index,pointer)=>{
      heap.fill(0,pointer,pointer+120);const v=new DataView(memory,pointer,120);v.setBigUint64(0,solid?0n:1n,true);
      new Float32Array(memory,pointer+8,24).set([0,0,2,0,2,2,0,2,0,0,1,0,1,1,0,1,...(solid?[1,0,0,0.5]:[1,1,1,1]),0,0,0,0]);
      v.setUint32(108,1,true);return 1;
    }};
  heap.set([255,0,0,255,0,255,0,255,0,0,255,255,255,255,0,255],1024);
  new Float32Array(memory,800,4).set([0,0,1,1]);
  const renderer=createRenderer(module,canvas,error=>{throw error;}),gl=canvas.getContext('webgl2');
  const pixels=()=>{const out=new Uint8Array(16);gl.readPixels(0,0,2,2,gl.RGBA,gl.UNSIGNED_BYTE,out);return [...out];};
  const equal=(actual,expected)=>{if(actual.some((v,i)=>Math.abs(v-expected[i])>1))throw new Error('RENDERER_PIXELS_MISMATCH:'+JSON.stringify(actual));};
  renderer.render(1,2,2);
  equal(pixels(),[0,0,255,255,255,255,0,255,255,0,0,255,0,255,0,255]);
  // Identical scene skips redundant redraws while preserving rendered pixels.
  renderer.render(1,2,2);
  equal(pixels(),[0,0,255,255,255,255,0,255,255,0,0,255,0,255,0,255]);
  heap.fill(255,1024,1040);generation++;renderer.render(1,2,2);equal(pixels(),Array(16).fill(255));
  solid=true;renderer.render(1,2,2);equal(pixels(),Array(4).fill([128,0,127,255]).flat());
  if(gl.getError()!==gl.NO_ERROR)throw new Error('RENDERER_WEBGL_ERROR');
  renderer.close();if(freed!==1)throw new Error('RENDERER_VIEW_NOT_RELEASED');
  checkCrossfadeRenderer();
  checkMinifiedSprites();
  checkMinifiedCrossfade();
}

function checkCrossfadeRenderer() {
  const canvas=document.createElement('canvas'),memory=new ArrayBuffer(4096),heap=new Uint8Array(memory);
  const first=[[200,20,40,128],[20,200,40,128]],second=[[10,160,30,64],[180,10,30,64]];
  for(let row=0;row<2;row++)for(let column=0;column<2;column++){
    heap.set(first[row],1024+(row*2+column)*4);heap.set(second[row],1040+(row*2+column)*4);
  }
  new Float32Array(memory,800,4).set([0,0,1,1]);
  let generation=1,fade=true,weights=[0.5,0.5],freed=0;
  const descriptor=(pointer,id,left,width,color)=>{
    heap.fill(0,pointer,pointer+120);const view=new DataView(memory,pointer,120);view.setBigUint64(0,id,true);
    new Float32Array(memory,pointer+8,24).set([left,0,left+width,0,left+width,2,left,2,
      0,0,1,0,1,1,0,1,...color,0,0,0,0]);view.setUint32(108,1,true);
  };
  const module={HEAPU8:heap,_malloc:()=>256,_free:()=>{freed++;},
    _sena_host_scene_texture_count:()=>fade?2:0,
    _sena_host_scene_texture:(_handle,index,pointer)=>{
      const view=new DataView(memory,pointer,32);view.setBigUint64(0,BigInt(index+1),true);view.setBigUint64(8,1n,true);
      for(const [at,value] of [[16,2],[20,2],[24,1024+index*16],[28,16]])view.setUint32(at,value,true);return 1;
    },
    _sena_host_scene_crossfade_count:()=>fade?1:0,
    _sena_host_scene_crossfade:(_handle,_index,pointer)=>{
      const view=new DataView(memory,pointer,272);view.setBigUint64(0,77n,true);view.setBigUint64(8,BigInt(generation),true);
      new Float32Array(memory,pointer+16,4).set([0,0,3,2]);
      descriptor(pointer+32,1n,0,2,[1,1,1,weights[0]]);
      descriptor(pointer+152,2n,1,2,[1,1,1,weights[1]]);return 1;
    },
    _sena_host_scene_clear_color:()=>800,_sena_host_scene_draw_count:()=>1,
    _sena_host_scene_draw:(_handle,_index,pointer)=>{
      descriptor(pointer,fade?77n:0n,0,3,fade?[1,1,1,1]:[1,0,0,0.5]);return 1;
    }};
  const renderer=createRenderer(module,canvas,error=>{throw error;}),gl=canvas.getContext('webgl2');
  const expected=()=>{
    const result=[];
    // Independent PAL reference: round each premultiplied contribution to
    // RGBA8, saturating-add the layers, unpremultiply, then blend on blue.
    for(let row=1;row>=0;row--)for(let column=0;column<3;column++){
      const sum=[0,0,0,0];
      for(let layer=0;layer<2;layer++){
        if(column<layer||column>=layer+2)continue;
        const pixel=(layer?second:first)[row],alpha=pixel[3]*weights[layer];
        for(let c=0;c<3;c++)sum[c]=Math.min(255,sum[c]+Math.round(pixel[c]*alpha/255));
        sum[3]=Math.min(255,sum[3]+Math.round(alpha));
      }
      for(let c=0;c<3;c++){
        const straight=sum[3]?Math.floor((sum[c]*255+Math.floor(sum[3]/2))/sum[3]):0;
        result.push(Math.round(straight*sum[3]/255+(c===2?255-sum[3]:0)));
      }
      result.push(255);
    }
    return result;
  };
  const check=(wanted)=>{
    renderer.render(1,3,2);const actual=new Uint8Array(24);gl.readPixels(0,0,3,2,gl.RGBA,gl.UNSIGNED_BYTE,actual);
    if(actual.some((v,i)=>Math.abs(v-wanted[i])>1))throw new Error('CROSSFADE_PIXELS_MISMATCH:'+JSON.stringify([...actual]));
    if(gl.getError()!==gl.NO_ERROR)throw new Error('CROSSFADE_WEBGL_ERROR');
  };
  check(expected());weights=[0.25,0.75];generation++;check(expected());
  fade=false;check(Array(6).fill([128,0,127,255]).flat());
  renderer.close();if(freed!==1)throw new Error('CROSSFADE_VIEW_NOT_RELEASED');
}

function checkMinifiedSprites() {
  const render = ({width, height, pixels, target, quad, uv = [0,0,1,0,1,1,0,1]}) => {
    const canvas=document.createElement('canvas'),memory=new ArrayBuffer(4096),heap=new Uint8Array(memory);
    heap.set(pixels,1024);new Float32Array(memory,800,4).set([0,0,1,1]);
    const module={HEAPU8:heap,_malloc:()=>256,_free:()=>{},_sena_host_scene_crossfade_count:()=>0,
      _sena_host_scene_texture_count:()=>1,_sena_host_scene_clear_color:()=>800,_sena_host_scene_draw_count:()=>1,
      _sena_host_scene_texture:(_h,_i,p)=>{const v=new DataView(memory,p,32);v.setBigUint64(0,1n,true);v.setBigUint64(8,1n,true);for(const [at,n]of[[16,width],[20,height],[24,1024],[28,pixels.length]])v.setUint32(at,n,true);return 1;},
      _sena_host_scene_draw:(_h,_i,p)=>{heap.fill(0,p,p+120);const v=new DataView(memory,p,120);v.setBigUint64(0,1n,true);new Float32Array(memory,p+8,24).set([...quad,...uv,1,1,1,1,0,0,0,0]);v.setUint32(108,1,true);return 1;}};
    const renderer=createRenderer(module,canvas,e=>{throw e;});
    try{renderer.render(1,...target);const gl=canvas.getContext('webgl2'),out=new Uint8Array(target[0]*target[1]*4);gl.readPixels(0,0,...target,gl.RGBA,gl.UNSIGNED_BYTE,out);if(gl.getError())throw new Error('MINIFY_WEBGL_ERROR');return [...out];}finally{renderer.close();}
  };
  const equal=(actual,wanted,name)=>{if(actual.some((v,i)=>Math.abs(v-wanted[i])>1))throw new Error(name+':'+JSON.stringify(actual));};
  // Hidden green in transparent texels must not contaminate the red silhouette.
  const pixels=[255,0,0,255,...Array(3).fill([0,255,0,0]).flat()];
  equal(render({width:2,height:2,pixels,target:[1,1],quad:[0,0,1,0,1,1,0,1]}),[64,0,191,255],'MINIFY_ALPHA_COVERAGE');
  equal(render({width:2,height:2,pixels,target:[1,1],quad:[1,0,1,1,0,1,0,0]}),[64,0,191,255],'ROTATED_MINIFY_ALPHA');
  // Fractional placement reaches beyond the selected atlas cell's first center.
  const atlas=Array(2).fill([0,255,0,255,255,0,0,255,255,0,0,255,0,0,255,255]).flat();
  equal(render({width:4,height:2,pixels:atlas,target:[2,1],quad:[.4,0,1.9,0,1.9,1,.4,1],uv:[.25,0,.75,0,.75,1,.25,1]}),[255,0,0,255,255,0,0,255],'MINIFY_ATLAS_BLEED');
  const gradient=Array.from({length:16},(_,i)=>[i%4*80,Math.floor(i/4)*80,0,255]).flat();
  const levels=[13,120,227];
  equal(render({width:4,height:4,pixels:gradient,target:[3,3],quad:[0,0,3,0,3,3,0,3]}),[...levels].reverse().flatMap(g=>levels.flatMap(r=>[r,g,0,255])),'MINIFY_SEVENTY_FIVE_PERCENT');
  const strip=[255,0,0,255,0,255,0,255];
  equal(render({width:2,height:1,pixels:strip,target:[4,1],quad:[0,0,4,0,4,1,0,1]}),[...strip.slice(0,4),...strip.slice(0,4),...strip.slice(4),...strip.slice(4)],'UPSCALE_NEAREST_PRESERVED');
}

function checkMinifiedCrossfade() {
  const canvas=document.createElement('canvas'),memory=new ArrayBuffer(4096),heap=new Uint8Array(memory);
  new Float32Array(memory,800,4).set([0,0,1,1]);
  heap.set([255,0,0,255,...Array(3).fill([0,255,255,0]).flat()],1024);
  heap.set([0,255,0,255,...Array(3).fill([255,0,255,0]).flat()],1040);
  const descriptor=(p,id,weight)=>{heap.fill(0,p,p+120);const v=new DataView(memory,p,120);v.setBigUint64(0,id,true);new Float32Array(memory,p+8,24).set([0,0,1,0,1,1,0,1,0,0,1,0,1,1,0,1,1,1,1,weight,0,0,0,0]);v.setUint32(108,1,true);};
  const module={HEAPU8:heap,_malloc:()=>256,_free:()=>{},_sena_host_scene_texture_count:()=>2,
    _sena_host_scene_texture:(_h,i,p)=>{const v=new DataView(memory,p,32);v.setBigUint64(0,BigInt(i+1),true);v.setBigUint64(8,1n,true);for(const [at,n]of[[16,2],[20,2],[24,1024+i*16],[28,16]])v.setUint32(at,n,true);return 1;},
    _sena_host_scene_crossfade_count:()=>1,_sena_host_scene_crossfade:(_h,_i,p)=>{const v=new DataView(memory,p,272);v.setBigUint64(0,77n,true);v.setBigUint64(8,1n,true);new Float32Array(memory,p+16,4).set([0,0,1,1]);descriptor(p+32,1n,.5);descriptor(p+152,2n,.5);return 1;},
    _sena_host_scene_clear_color:()=>800,_sena_host_scene_draw_count:()=>1,_sena_host_scene_draw:(_h,_i,p)=>{descriptor(p,77n,1);return 1;}};
  const renderer=createRenderer(module,canvas,e=>{throw e;});
  try{renderer.render(1,1,1);const gl=canvas.getContext('webgl2'),out=new Uint8Array(4);gl.readPixels(0,0,1,1,gl.RGBA,gl.UNSIGNED_BYTE,out);if(out.some((n,i)=>Math.abs(n-[32,32,191,255][i])>1))throw new Error('MINIFY_CROSSFADE_COVERAGE:'+JSON.stringify([...out]));if(gl.getError())throw new Error('MINIFY_CROSSFADE_WEBGL_ERROR');}finally{renderer.close();}
}
