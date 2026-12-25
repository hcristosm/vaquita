# References

What VAQUITA uses today, and where. All code is original; none was copied from the projects below.

| Source | Used in |
|---|---|
| Whidden, P. J. et al. (2019). *Fast Algorithms for Slow Moving Asteroids: Constraints on the Distribution of Kuiper Belt Objects*. AJ 157, 119. DOI [10.3847/1538-3881/aafd2d](https://doi.org/10.3847/1538-3881/aafd2d) | psi/phi formulation and likelihood search, `src/lib.rs` |
| Steele, G. L.; Lea, D.; Flood, C. H. (2014). *Fast splittable pseudorandom number generators*. OOPSLA 2014, 453-472. DOI [10.1145/2660193.2660195](https://doi.org/10.1145/2660193.2660195) | SplitMix64 generator, `src/synth.rs` |
| Box, G. E. P.; Muller, M. E. (1958). *A Note on the Generation of Random Normal Deviates*. Ann. Math. Statist. 29, 610-611. DOI [10.1214/aoms/1177706645](https://doi.org/10.1214/aoms/1177706645) | Gaussian noise, `src/synth.rs` |
| FITS Standard 4.0, IAU FITS Working Group (2018). [PDF](https://fits.gsfc.nasa.gov/standard40/fits_standard40aa-le.pdf). RICE compression, quantization and dithering: sections 10.2 to 10.4 and Appendix I | `src/fits.rs` |
| ZTF difference images and PSFs, from [IRSA](https://irsa.ipac.caltech.edu/Missions/ztf.html). Bellm, E. C. et al. (2019), PASP 131, 018002, DOI [10.1088/1538-3873/aaecbe](https://doi.org/10.1088/1538-3873/aaecbe); Masci, F. J. et al. (2019), PASP 131, 018003, DOI [10.1088/1538-3873/aae8ac](https://doi.org/10.1088/1538-3873/aae8ac) | validation data, `src/fetch.rs` |
| Zhai, C. et al. (2020). *Synthetic Tracking Using ZTF Deep Drilling Data Sets*. PASP 132, 064502. DOI [10.1088/1538-3873/ab828b](https://doi.org/10.1088/1538-3873/ab828b) | choice of the validation sequence |
| Berthier, J. et al. (2006). *SkyBoT, a new VO service to identify Solar System objects*. ASP Conf. Ser. 351, 367. Bibcode 2006ASPC..351..367B. This research has made use of the SkyBoT VO tool | known asteroids, `src/known.rs` |
| TPV world coordinate system, [FITS registry](https://fits.gsfc.nasa.gov/registry/tpvwcs/tpv.html) | `src/wcs.rs` |
| Fliegel, H. F.; Van Flandern, T. C. (1968). *Letters to the editor: a machine algorithm for processing calendar dates*. Commun. ACM 11, 657. DOI [10.1145/364096.364097](https://doi.org/10.1145/364096.364097) | Julian date, `src/fetch.rs` |
| Hoffleit, D.; Warren, W. H. Jr. (1991). *The Bright Star Catalogue*, 5th revised ed., [CDS V/50](https://cdsarc.cds.unistra.fr/viz-bin/cat/V/50). Stars brighter than V 4, taken from the [JSON version by Bretton Wade](https://github.com/brettonw/YaleBrightStarCatalog) (MIT) | sky map, `src/stars.tsv` |
| [egui and eframe](https://github.com/emilk/egui) (MIT or Apache-2.0) | dependency, viewer window |
| [wgpu](https://github.com/gfx-rs/wgpu) (MIT or Apache-2.0) | dependency, search on the GPU, `src/gpu.rs` |
| [sha2](https://github.com/RustCrypto/hashes) (MIT or Apache-2.0) | dependency, file checksums |

Used only to check results (`tools/compare_kbmod.py`): astropy and [KBMOD](https://github.com/dirac-institute/kbmod) (BSD-2-Clause), commit `127d0abe5e5f2ff116892634f562d221dcd78ce2`.

## Data acknowledgements

This research has made use of the NASA/IPAC Infrared Science Archive, which is funded by the National Aeronautics and Space Administration and operated by the California Institute of Technology.

ZTF, on the Samuel Oschin Telescope 48-inch at Palomar: "Supported by the National Science Foundation and a collaboration including current partners Caltech, IPAC, the Oskar Klein Center at Stockholm University, the University of Maryland, the University of California at Berkeley, the University of Wisconsin at Milwaukee, University of Warwick, Ruhr University, Cornell University, Northwestern University and Drexel University. Operations are conducted by COO, IPAC, and UW."
