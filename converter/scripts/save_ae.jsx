// Used only inside an isolated background After Effects instance.
(function () {
    if (app.project && (app.project.file || app.project.numItems || app.project.dirty)) return;
    $.global.mocoBatch = true;
    app.beginSuppressDialogs();
    try {
        /*CAMERA*/
        var dest = new File(File($.fileName).parent.fsName + "/camera.aep");
        if (!dest.exists && app.project.numItems > 1) app.project.save(dest);
    } finally {
        app.endSuppressDialogs(false);
        if (app.project) app.project.close(CloseOptions.DO_NOT_SAVE_CHANGES);
        app.quit();
    }
})();
