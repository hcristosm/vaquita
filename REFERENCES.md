# References

What VAQUITA uses today, and where. All code is original; none was copied from the projects below.

| Source | Used in |
|---|---|
| Whidden, P. J. et al. (2019). *Fast Algorithms for Slow Moving Asteroids: Constraints on the Distribution of Kuiper Belt Objects*. AJ 157, 119. DOI [10.3847/1538-3881/aafd2d](https://doi.org/10.3847/1538-3881/aafd2d) | psi/phi formulation and likelihood search, `src/lib.rs` |
| Steele, G. L.; Lea, D.; Flood, C. H. (2014). *Fast splittable pseudorandom number generators*. OOPSLA 2014, 453-472. DOI [10.1145/2660193.2660195](https://doi.org/10.1145/2660193.2660195) | SplitMix64 generator, `src/synth.rs` |
| Box, G. E. P.; Muller, M. E. (1958). *A Note on the Generation of Random Normal Deviates*. Ann. Math. Statist. 29, 610-611. DOI [10.1214/aoms/1177706645](https://doi.org/10.1214/aoms/1177706645) | Gaussian noise, `src/synth.rs` |
| FITS Standard 4.0, IAU FITS Working Group (2018). [PDF](https://fits.gsfc.nasa.gov/standard40/fits_standard40aa-le.pdf). RICE compression, quantization and dithering: sections 10.2 to 10.4 and Appendix I | `src/fits.rs` |
| ZTF difference images and PSFs, IRSA/IPAC. [Archive](https://irsa.ipac.caltech.edu/Missions/ztf.html). Official acknowledgement still to be added | test data |

Used only to check results (`tools/compare_kbmod.py`): astropy and [KBMOD](https://github.com/dirac-institute/kbmod) (BSD-2-Clause), commit `127d0abe5e5f2ff116892634f562d221dcd78ce2`.
