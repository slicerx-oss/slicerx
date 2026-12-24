### Fixed

- `slicerx_design_save` 1.2.1 (from 1.2.0) keeps letters and digits of every script in the file name, from the design's name or `file_name`: a design named 花瓶 saves as `花瓶.3mf`. Before, a name with no Latin letters was saved as `design.3mf`, so a second such design replaced the first one's file.
