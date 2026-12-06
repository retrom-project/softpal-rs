mergeInto(LibraryManager.library, {
  retrom_softpal_save: function(slot, width, height, pixels, length) {
    Module['retromSave'](slot, width, height, HEAPU8.slice(pixels, pixels + length));
  }
});
