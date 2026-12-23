// Evaluated world-space basis, including parenting, point of interest and roll.
// Open only in a fresh AfterFX.com -m -noui instance. Never save the source.
(function () {
    if (app.project && (app.project.file || app.project.numItems || app.project.dirty)) return;
    var folder = File($.fileName).parent.fsName;
    function write(name, text) {
        var f = new File(folder + "/" + name);
        f.encoding = "UTF-8";
        if (!f.open("w")) throw Error("AE script file write permission required");
        f.write(text);
        f.close();
    }
    function quote(s) {
        return '"' + s.replace(/["\\\x00-\x1f]/g, function (c) {
            return "\\u" + ("000" + c.charCodeAt(0).toString(16)).slice(-4);
        }) + '"';
    }
    function read(path, shot) {
        if (!app.open(new File(path))) throw Error("Cannot open AEP");
        var list = [], i, j, item, cameras;
        for (i=1; i<=app.project.numItems; i++) {
            item = app.project.item(i);
            if (!(item instanceof CompItem)) continue;
            cameras = [];
            for (j=1; j<=item.numLayers; j++)
                if (item.layer(j) instanceof CameraLayer) cameras.push(item.layer(j));
            if (cameras.length) list.push({comp:item, cams:cameras});
        }
        if (!list.length) throw Error("No camera in project");
        list.sort(function (a,b) {
            var x=a.comp, y=b.comp;
            return x.name === y.name ? x.id-y.id : x.name < y.name ? -1 : 1;
        });
        if (!shot && list.length===1) shot=1;
        if (!(shot>=1 && shot<=list.length)) {
            var names=[];
            for (i=0; i<list.length; i++) names.push((i+1)+"  "+list[i].comp.name);
            throw Error("Select shot / \u8bf7\u586b\u5199\u955c\u5934\u5e8f\u53f7: "+names.join("; "));
        }
        item=list[shot-1];
        if (item.cams.length!==1) throw Error("Exactly one camera required per comp");
        var c=item.comp, cam=item.cams[0], n=Math.round(c.duration/c.frameDuration);
        if (!cam.enabled || cam.inPoint>0.000001 || cam.outPoint<c.duration-0.000001 ||
            c.pixelAspect!==1 || Math.abs(c.frameRate-25)>0.000001 || n<1 || n>5000 ||
            Math.abs(c.duration/c.frameDuration-n)>0.00001 || !(c.displayStartFrame>=0))
            throw Error("Expected 25 fps, square pixels and one full-length camera (1-5000 frames)");
        if (c.comment.indexOf("px/m")>=0 && !/(\||^)\s*1000 px\/m\b/.test(c.comment))
            throw Error("Scale must be 1000 px/m");
        var optics=cam.property("ADBE Camera Options Group");
        var zoom=optics.property("ADBE Camera Zoom"), focus=optics.property("ADBE Camera Focus Distance");
        var iris=optics.property("ADBE Camera Aperture");
        var marks=cam.property("ADBE Marker"), keys=[];
        for (i=1; i<=marks.numKeys; i++) {
            var text=marks.keyValue(i).comment;
            if (text.indexOf("MoCoV1:")!==0) continue;
            var parts=text.slice(7).split(",");
            if (parts.length!==16 || Math.abs(marks.keyTime(i)/c.frameDuration-keys.length)>0.00001)
                throw Error("Broken MoCo context timing");
            for (j=0; j<parts.length; j++) {
                if (parts[j]==="" && j>=7) parts[j]=null;
                else if (parts[j]==="" || !isFinite(Number(parts[j]))) throw Error("Broken MoCo marker");
                else parts[j]=Number(parts[j]);
            }
            keys.push(parts);
        }
        if ((keys.length || c.comment.indexOf("MoCoV1:")>=0) && keys.length!==n)
            throw Error("Incomplete MoCo markers");
        if (c.comment.indexOf("MoCoV1:external")>=0)
            for (j=10;j<16;j++) if (keys[0][j]===null) throw Error("Missing external channel");
        if (c.comment.indexOf("MoCoV1:FIZ")>=0)
            for (j=7;j<10;j++) if (keys[0][j]===null) throw Error("Missing FIZ channel");
        var props=[], expr=[
            "toWorld([0,0,0])", "toWorldVec([1,0,0])", "toWorldVec([0,1,0])", "toWorldVec([0,0,1])"
        ];
        for (i=0; i<4; i++) {
            var probe=c.layers.addNull();
            probe.moveToEnd();
            probe.threeDLayer=true;
            var p=probe.property("ADBE Transform Group").property("ADBE Position");
            p.expression="thisComp.layer("+cam.index+")."+expr[i]+";";
            props.push(p);
        }
        var rows=[], lens=[];
        for (i=0; i<=(n-1)*4; i++) {
            var t=i*c.frameDuration/4, v=[];
            var z=zoom.valueAtTime(t,false), a=iris.valueAtTime(t,false);
            var l=[focus.valueAtTime(t,false)/1000,a>0 ? z/a : null,z*SENSOR_WIDTH/c.width];
            if (zoom.expressionError || focus.expressionError || iris.expressionError)
                throw Error("Invalid camera expression");
            var rail=0;
            for (j=6; j<16; j++) {
                var val=null;
                if (keys.length) {
                    var k=Math.floor(i/4), v1=keys[k][j], v2=keys[Math.min(k+1,n-1)][j];
                    if ((v1===null)!==(v2===null)) throw Error("Inconsistent MoCo marker");
                    if (v1!==null) val=v1+(v2-v1)*(i%4)/4;
                }
                if (j===6) rail=val===null ? 0 : val;
                else l.push(val);
            }
            for (j=0;j<l.length;j++) if (l[j]===null) l[j]="null";
            lens.push("["+l.join(",")+"]");
            for (j=0; j<4; j++) {
                v.push(props[j].valueAtTime(t,false));
                if (props[j].expressionError) throw Error(props[j].expressionError);
            }
            var x=v[0], r=v[1], d=v[2], f=v[3];
            var row=[(x[0]-c.width/2)/1000,x[2]/1000,(c.height/2-x[1])/1000,
                     r[0],r[2],-r[1],-d[0],-d[2],d[1],-f[0],-f[2],f[1],rail];
            rows.push("["+row.join(",")+"]");
        }
        return '{"name":'+quote(c.name)+',"first":'+c.displayStartFrame+
            ',"fps":25,"seed":'+(keys.length?"["+keys[0].slice(0,7).join(",")+"]":"null")+
            ',"lens":['+lens.join(",\n")+'],"frames":['+rows.join(",\n")+']}';
    }
    app.beginSuppressDialogs();
    try {
        write("take.json",read(INPUT_PATH,SHOT_INDEX));
    } catch (e) {
        write("error.txt",e.toString()+" (line "+e.line+")");
    } finally {
        app.endSuppressDialogs(false);
        if (app.project) app.project.close(CloseOptions.DO_NOT_SAVE_CHANGES);
        app.quit();
    }
})();
