# What swipe typing can write: the words of a layout are in the file with the
# layout's name, and which word follows which beside the file that leads to
wordsdir = pkgdatadir / 'words'
install_data('en.txt', 'en.pairs', install_dir: wordsdir)
foreach layout : ['us', 'gb', 'au']
  install_symlink(layout + '.txt', pointing_to: 'en.txt', install_dir: wordsdir)
endforeach
